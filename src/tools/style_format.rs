//! TOML-based style definitions for hot-reloading.
//!
//! This module defines the serialization format for theme files that can be
//! hot-reloaded at runtime. Themes are written in TOML and support:
//!
//! - Named color palettes with `$palette` references
//! - The common visual, layout, shape, shadow, and transform
//!   [`Style`](crate::api::Style) properties
//! - CSS-style `box_shadow` lists (stacked outer + inset shadows)
//! - CSS Grid templates and placement (`grid_columns`, `grid_column`, …)
//! - Multiple named styles per theme file
//!
//! # Example Theme File
//!
//! ```toml
//! [colors]
//! primary = "#3498db"
//! secondary = "#2ecc71"
//! background = "#1a1a2e"
//! surface = "#16213e"
//! text = "#ffffff"
//! error = "#e74c3c"
//! accent = "#9b59b6"
//!
//! [styles.card]
//! background = "$surface"
//! # Spacing and radii name a step on the design's scale ("md"), or give an
//! # exact measure in pixels (12.0).
//! corner_radius = "xl"
//! shadow_softness = 16.0
//! shadow_color = "#00000040"
//! shadow_offset = [0.0, 8.0]
//! padding = "lg"
//!
//! [styles.button]
//! background = "$primary"
//! corner_radius = "lg"
//! padding_trbl = ["md", "xl", "md", "xl"]
//! # Stacked: a soft drop shadow plus an inset top highlight.
//! box_shadow = "0 6px 8px #0000004d, inset 0 4px 8px #ffffff40"
//!
//! [styles.gallery]
//! # A responsive card grid — track lists use CSS grid-template syntax.
//! # Setting any grid container field switches the style to grid layout.
//! grid_columns = "repeat(auto-fill, minmax(280px, 1fr))"
//! grid_auto_rows = "120px"
//! gap = "lg"
//!
//! [styles.hero_card]
//! # Placement on the child, CSS grid-line syntax.
//! grid_column = "span 2"
//! ```

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::api::design::{Radius, Space};
use crate::api::{
    AlignContent, AlignItems, Color, Dimension, Display, FlexDirection, FlexWrap, GridAutoFlow,
    GridPlacement, GridTrack, JustifyContent, RepeatCount, Style, TextureId, TrackBound,
};
use crate::backend::materials::Shadow;

/// A complete theme definition containing colors and named styles.
///
/// Theme files are TOML documents with a `[colors]` section for the palette
/// and `[styles.<name>]` sections for each named style.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[non_exhaustive]
pub struct ThemeFile {
    /// Color palette for the theme.
    #[serde(default)]
    pub colors: ColorPalette,

    /// Named styles that can be referenced by ID.
    #[serde(default)]
    pub styles: HashMap<String, StyleDef>,
}

impl ThemeFile {
    /// Creates a new empty theme file.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a theme file by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this theme file by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Parses a theme file from TOML content.
    ///
    /// # Errors
    ///
    /// Returns an error if the TOML is invalid or doesn't match the expected schema.
    pub fn from_toml(content: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(content)
    }

    /// Serializes the theme file to TOML.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    /// Gets a style by name, converting it to a Lumina [`Style`].
    ///
    /// Returns `None` if the style name doesn't exist.
    pub fn get_style(&self, name: &str) -> Option<Style> {
        self.styles.get(name).map(|def| def.to_style(&self.colors))
    }

    /// Returns the names of all styles in this theme.
    pub fn style_names(&self) -> impl Iterator<Item = &str> {
        self.styles.keys().map(|s| s.as_str())
    }
}

/// Color palette for a theme.
///
/// Standard color names are provided as fields, with additional custom colors
/// available through the `custom` field.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ColorPalette {
    /// Primary brand color.
    #[serde(default = "default_primary")]
    pub primary: String,

    /// Secondary brand color.
    #[serde(default = "default_secondary")]
    pub secondary: String,

    /// Background color for the application.
    #[serde(default = "default_background")]
    pub background: String,

    /// Surface color for cards and elevated elements.
    #[serde(default = "default_surface")]
    pub surface: String,

    /// Text color.
    #[serde(default = "default_text")]
    pub text: String,

    /// Error/danger color.
    #[serde(default = "default_error")]
    pub error: String,

    /// Custom named colors beyond the standard palette.
    #[serde(flatten)]
    pub custom: HashMap<String, String>,
}

fn default_primary() -> String {
    "#3498db".to_string()
}
fn default_secondary() -> String {
    "#2ecc71".to_string()
}
fn default_background() -> String {
    "#1a1a2e".to_string()
}
fn default_surface() -> String {
    "#16213e".to_string()
}
fn default_text() -> String {
    "#ffffff".to_string()
}
fn default_error() -> String {
    "#e74c3c".to_string()
}

impl Default for ColorPalette {
    fn default() -> Self {
        Self {
            primary: default_primary(),
            secondary: default_secondary(),
            background: default_background(),
            surface: default_surface(),
            text: default_text(),
            error: default_error(),
            custom: HashMap::new(),
        }
    }
}

impl ColorPalette {
    /// Creates a new color palette with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a color palette by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this color palette by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Resolves a color reference to a hex string.
    ///
    /// If the reference starts with `$`, looks up the color in the palette.
    /// Otherwise, returns the string as-is (assumed to be a hex color).
    pub fn resolve<'a>(&'a self, reference: &'a str) -> &'a str {
        if let Some(name) = reference.strip_prefix('$') {
            match name {
                "primary" => &self.primary,
                "secondary" => &self.secondary,
                "background" => &self.background,
                "surface" => &self.surface,
                "text" => &self.text,
                "error" => &self.error,
                _ => self
                    .custom
                    .get(name)
                    .map(|s| s.as_str())
                    .unwrap_or("#ff00ff"),
            }
        } else {
            reference
        }
    }
}

/// A style definition in TOML format.
///
/// Covers the common visual, layout, shape, shadow, and transform
/// [`Style`](crate::api::Style) properties. All fields are optional —
/// unspecified fields use the default from [`Style::new()`].
///
/// # Color References
///
/// Color fields can use either:
/// - Hex colors: `"#ff0000"`, `"#f00"`, `"#ff000080"` (with alpha)
/// - Palette references: `"$primary"`, `"$surface"`, `"$error"`
///
/// # Dimension Values
///
/// Dimension fields accept strings in these formats:
/// - Fixed pixels: `"100px"` or `"100"`
/// - Percentage: `"50%"`
/// - Intrinsic content sizing: `"min-content"`, `"max-content"`, `"fit-content"`
/// - Auto sizing: `"auto"`
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[non_exhaustive]
pub struct StyleDef {
    // === Layout Properties ===
    /// Width of the view. Examples: `"100px"`, `"50%"`, `"fit-content"`, `"auto"`
    pub width: Option<String>,

    /// Height of the view.
    pub height: Option<String>,

    /// Minimum width.
    pub min_width: Option<String>,

    /// Minimum height.
    pub min_height: Option<String>,

    /// Maximum width.
    pub max_width: Option<String>,

    /// Maximum height.
    pub max_height: Option<String>,

    /// Flex direction: `"row"`, `"column"`, `"row-reverse"`, `"column-reverse"`
    pub flex_direction: Option<String>,

    /// Flex line wrapping: `"nowrap"` (default), `"wrap"`, `"wrap-reverse"`, `"balance"`, `"balance-reverse"`
    pub flex_wrap: Option<String>,

    /// Main axis alignment: `"start"`, `"end"`, `"center"`, `"space-between"`, `"space-around"`, `"space-evenly"`
    pub justify_content: Option<String>,

    /// Cross axis alignment: `"stretch"`, `"start"`, `"end"`, `"center"`
    pub align_items: Option<String>,

    /// How free cross-axis space is shared among lines: `"stretch"`, `"start"`,
    /// `"end"`, `"center"`, `"space-between"`, `"space-around"`, `"space-evenly"`
    pub align_content: Option<String>,

    /// This view's own cross-axis alignment: `"auto"` (follow the parent),
    /// `"stretch"`, `"start"`, `"end"`, `"center"`
    pub align_self: Option<String>,

    /// Flex grow factor.
    pub flex_grow: Option<f32>,

    /// Flex shrink factor.
    pub flex_shrink: Option<f32>,

    /// Flex basis — starting main-axis size before growing/shrinking.
    /// Examples: `"0px"`, `"25%"`, `"auto"`
    pub flex_basis: Option<String>,

    /// Gap between children.
    pub gap: Option<ScaleValue>,

    /// Gap between rows, overriding `gap` on the row axis.
    pub row_gap: Option<ScaleValue>,

    /// Gap between columns, overriding `gap` on the column axis.
    pub column_gap: Option<ScaleValue>,

    // === Grid Properties ===
    /// Layout algorithm: `"flex"` (default) or `"grid"`.
    ///
    /// Only needed for grids with purely implicit tracks — setting any grid
    /// container field below switches to grid automatically, mirroring the
    /// [`Style`](crate::api::Style) builders.
    pub display: Option<String>,

    /// Explicit column tracks in CSS grid-template syntax.
    ///
    /// Tracks are space-separated: `auto`, `min-content`, `max-content`,
    /// lengths (`240px` or bare `240`), `50%`, `1fr`, `fit-content(200px)`,
    /// `minmax(280px, 1fr)`, and `repeat(count, tracks)` where count is a
    /// number, `auto-fill`, or `auto-fit`.
    /// Example: `"repeat(auto-fill, minmax(280px, 1fr))"`.
    pub grid_columns: Option<String>,

    /// Explicit row tracks (same syntax as `grid_columns`).
    pub grid_rows: Option<String>,

    /// Sizing of implicit rows created by auto-placement (same syntax).
    pub grid_auto_rows: Option<String>,

    /// Sizing of implicit columns created by auto-placement (same syntax).
    pub grid_auto_columns: Option<String>,

    /// How auto-placed children flow into tracks: `"row"` (default) or `"column"`.
    pub grid_auto_flow: Option<String>,

    /// This style's column placement within its grid **parent**, in CSS
    /// grid-line syntax: `"auto"`, `"span 2"`, `"3"`, `"2 / 4"`, `"2 / span 3"`.
    /// Lines are 1-based; negative lines count from the end. Does not switch
    /// the style itself to grid layout.
    pub grid_column: Option<String>,

    /// This style's row placement within its grid parent (same syntax as
    /// `grid_column`).
    pub grid_row: Option<String>,

    /// Uniform margin on all sides.
    pub margin: Option<f32>,

    /// Individual margin values [top, right, bottom, left].
    pub margin_trbl: Option<[f32; 4]>,

    // === Visual Properties ===
    /// Background color (hex or `$palette` reference).
    pub background: Option<String>,

    /// Uniform corner radius for all corners.
    pub corner_radius: Option<ScaleValue>,

    /// Individual corner radii [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: Option<[ScaleValue; 4]>,

    /// Border width in pixels.
    pub border_width: Option<f32>,

    /// Border color (hex or `$palette` reference).
    pub border_color: Option<String>,

    /// CSS-style `box-shadow` list: one or more comma-separated shadows, each
    /// `[inset] <x> <y> [blur] [spread] <color>` (lengths in px, color hex or
    /// `$palette`). Example: `"0 6px 8px #0000004d, inset 0 4px 8px 4px $shade"`.
    /// Takes precedence over the single `shadow_*` fields when present.
    pub box_shadow: Option<String>,

    /// Single-shadow shorthand: blur radius (softness). Prefer `box_shadow`.
    pub shadow_softness: Option<f32>,

    /// Single-shadow shorthand: colour (hex or `$palette` reference).
    pub shadow_color: Option<String>,

    /// Single-shadow shorthand: offset [x, y].
    pub shadow_offset: Option<[f32; 2]>,

    /// Uniform padding on all sides.
    pub padding: Option<ScaleValue>,

    /// Individual padding values [top, right, bottom, left].
    pub padding_trbl: Option<[ScaleValue; 4]>,

    /// Enable backdrop blur effect.
    pub backdrop: Option<bool>,

    /// Backdrop blur amount.
    pub backdrop_blur: Option<f32>,

    // === Transform Properties ===
    /// Horizontal skew/shear factor.
    pub skew_x: Option<f32>,

    /// Rotation angle in radians.
    pub rotation: Option<f32>,

    /// Rotation angle in degrees (converted to radians).
    pub rotation_degrees: Option<f32>,

    // === Material Properties ===
    /// Texture ID for material blending.
    pub texture_id: Option<u32>,

    /// Blend factor between color and texture (0.0-1.0).
    pub texture_mix: Option<f32>,

    /// Texture tiling scale [x, y].
    pub texture_scale: Option<[f32; 2]>,

    // === Distortion Properties ===
    /// SDF distortion strength for wobbly edges.
    pub distortion: Option<f32>,
}

impl StyleDef {
    /// Creates a new empty style definition.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the `box_shadow` field from a list of shadows (typically a
    /// [`Style`](crate::api::Style)'s `box_shadows`), serializing them to the
    /// CSS-style string form for a shareable theme file. The inverse of how
    /// [`to_style`](Self::to_style) reads them; the round-trip is lossless. An
    /// empty list clears the field.
    pub fn with_box_shadows(mut self, shadows: &[Shadow]) -> Self {
        self.box_shadow = if shadows.is_empty() {
            None
        } else {
            Some(format_box_shadow_list(shadows))
        };
        self
    }

    /// Converts this definition to a Lumina [`Style`], resolving color references.
    pub fn to_style(&self, palette: &ColorPalette) -> Style {
        let mut style = Style::new();

        // Layout properties
        if let Some(w) = &self.width {
            style.width = parse_dimension(w);
        }
        if let Some(h) = &self.height {
            style.height = parse_dimension(h);
        }
        if let Some(w) = &self.min_width {
            style.min_width = parse_dimension(w);
        }
        if let Some(h) = &self.min_height {
            style.min_height = parse_dimension(h);
        }
        if let Some(w) = &self.max_width {
            style.max_width = parse_dimension(w);
        }
        if let Some(h) = &self.max_height {
            style.max_height = parse_dimension(h);
        }
        if let Some(fd) = &self.flex_direction {
            style.flex_direction = parse_flex_direction(fd);
        }
        if let Some(fw) = &self.flex_wrap {
            style.flex_wrap = parse_flex_wrap(fw);
        }
        if let Some(jc) = &self.justify_content {
            style.justify_content = parse_justify_content(jc);
        }
        if let Some(ai) = &self.align_items {
            style.align_items = parse_align_items(ai);
        }
        if let Some(ac) = &self.align_content {
            style.align_content = parse_align_content(ac);
        }
        if let Some(a) = &self.align_self {
            style.align_self = parse_align_self(a);
        }
        if let Some(fg) = self.flex_grow {
            style.flex_grow = fg;
        }
        if let Some(fs) = self.flex_shrink {
            style.flex_shrink = fs;
        }
        if let Some(fb) = &self.flex_basis {
            style.flex_basis = parse_dimension(fb);
        }
        if let Some(g) = self.gap.as_ref().and_then(|v| v.space("gap")) {
            style = style.gap(g);
        }
        if let Some(g) = self.row_gap.as_ref().and_then(|v| v.space("row_gap")) {
            style = style.row_gap(g);
        }
        if let Some(g) = self.column_gap.as_ref().and_then(|v| v.space("column_gap")) {
            style = style.column_gap(g);
        }
        if let Some(m) = self.margin {
            style = style.margin(m);
        }
        if let Some([top, right, bottom, left]) = self.margin_trbl {
            style = style.margin_edges(top, right, bottom, left);
        }

        // Grid properties. Container fields switch the display to grid,
        // mirroring the Style builders' auto-promotion; placement fields
        // don't (the parent decides the layout algorithm, as in CSS).
        if let Some(d) = &self.display {
            style.display = parse_display(d);
        }
        if let Some(t) = &self.grid_columns {
            style.grid_style_mut().template_columns = parse_track_list(t);
            style.display = Display::Grid;
        }
        if let Some(t) = &self.grid_rows {
            style.grid_style_mut().template_rows = parse_track_list(t);
            style.display = Display::Grid;
        }
        if let Some(t) = &self.grid_auto_rows {
            style.grid_style_mut().auto_rows = parse_track_list(t);
            style.display = Display::Grid;
        }
        if let Some(t) = &self.grid_auto_columns {
            style.grid_style_mut().auto_columns = parse_track_list(t);
            style.display = Display::Grid;
        }
        if let Some(flow) = &self.grid_auto_flow {
            style.grid_style_mut().auto_flow = parse_grid_auto_flow(flow);
            style.display = Display::Grid;
        }
        if let Some(p) = &self.grid_column {
            style.grid_style_mut().column = parse_grid_placement(p);
        }
        if let Some(p) = &self.grid_row {
            style.grid_style_mut().row = parse_grid_placement(p);
        }

        // Visual properties
        if let Some(bg) = &self.background {
            style.background = resolve_color(bg, palette);
        }
        if let Some(r) = self
            .corner_radius
            .as_ref()
            .and_then(|v| v.radius("corner_radius"))
        {
            style = style.corner_radius(r);
        }
        if let Some(r) = self
            .corner_radii
            .as_ref()
            .and_then(|v| each(v, |v| v.radius("corner_radii")))
        {
            style = style.corner_radii(r);
        }
        if let Some(bw) = self.border_width {
            let color = self
                .border_color
                .as_ref()
                .map(|bc| resolve_color(bc, palette))
                .unwrap_or(Color::TRANSPARENT);
            style = style.border(bw, color);
        } else if let Some(bc) = &self.border_color {
            // Color without width: update color on existing borders
            let color = resolve_color(bc, palette);
            let edges = style.border_edges().map(|e| e.map(|(w, _)| (w, color)));
            style.set_border_edges(edges);
        }
        // Shadows: the `box_shadow` list (full, stacked) wins; otherwise fall
        // back to the single-shadow `shadow_*` shorthand.
        if let Some(spec) = &self.box_shadow {
            style.effects_mut().box_shadows = parse_box_shadow_list(spec, palette);
        } else if self.shadow_softness.is_some()
            || self.shadow_color.is_some()
            || self.shadow_offset.is_some()
        {
            let existing = style.box_shadows().first().copied();
            let blur = self
                .shadow_softness
                .or(existing.map(|s| s.blur))
                .unwrap_or(0.0);
            let color = self
                .shadow_color
                .as_ref()
                .map(|c| resolve_color(c, palette))
                .or(existing.map(|s| s.color))
                .unwrap_or(Color::BLACK);
            let offset = self
                .shadow_offset
                .or(existing.map(|s| s.offset))
                .unwrap_or([0.0, 0.0]);
            style.effects_mut().box_shadows = vec![Shadow {
                offset,
                blur,
                spread: 0.0,
                color,
                inset: false,
            }];
        }
        if let Some(p) = self.padding.as_ref().and_then(|v| v.space("padding")) {
            style = style.padding(p);
        }
        if let Some([top, right, bottom, left]) = self
            .padding_trbl
            .as_ref()
            .and_then(|v| each(v, |v| v.space("padding_trbl")))
        {
            style = style.padding_edges(top, right, bottom, left);
        }
        if let Some(b) = self.backdrop {
            style.backdrop = b;
        }
        if let Some(bb) = self.backdrop_blur {
            style.backdrop_blur = bb;
        }

        // Transform properties
        if let Some(sx) = self.skew_x {
            style.skew_x = sx;
        }
        if let Some(r) = self.rotation {
            style.rotation = r;
        }
        if let Some(rd) = self.rotation_degrees {
            style.rotation = rd * std::f32::consts::PI / 180.0;
        }

        // Material properties
        if let Some(tid) = self.texture_id {
            style.effects_mut().texture = TextureId(tid);
        }
        if let Some(tm) = self.texture_mix {
            style.effects_mut().texture_mix = tm;
        }
        if let Some(ts) = self.texture_scale {
            style.effects_mut().texture_scale = ts;
        }

        // Distortion properties
        if let Some(d) = self.distortion {
            style.effects_mut().distortion = d;
        }

        style
    }
}

/// Resolves a color string to a [`Color`].
///
/// If the string starts with `$`, looks up the color in the palette.
/// Otherwise, parses as a hex color.
///
/// Supports hex formats:
/// - `#RGB` (4-bit per channel)
/// - `#RRGGBB` (8-bit per channel)
/// - `#RRGGBBAA` (8-bit per channel with alpha)
pub fn resolve_color(s: &str, palette: &ColorPalette) -> Color {
    let hex = palette.resolve(s);
    parse_hex_color(hex)
}

/// Parses a CSS-style `box-shadow` comma-list into a list of [`Shadow`]s.
/// Malformed entries (missing the required x/y offsets) are skipped so a single
/// typo in a shared theme degrades gracefully rather than dropping the rest.
fn parse_box_shadow_list(spec: &str, palette: &ColorPalette) -> Vec<Shadow> {
    spec.split(',')
        .filter_map(|part| parse_one_shadow(part, palette))
        .collect()
}

/// Parses one shadow: `[inset] <x> <y> [blur] [spread] <color>`. Lengths are in
/// pixels (a bare number or `Npx`); the colour is a hex literal or `$palette`
/// reference and may appear first or last. Returns `None` if x/y are missing.
fn parse_one_shadow(spec: &str, palette: &ColorPalette) -> Option<Shadow> {
    let mut inset = false;
    let mut color: Option<Color> = None;
    let mut lengths: Vec<f32> = Vec::new();

    for tok in spec.split_whitespace() {
        if tok.eq_ignore_ascii_case("inset") {
            inset = true;
        } else if tok.starts_with('#') || tok.starts_with('$') {
            color = Some(resolve_color(tok, palette));
        } else if let Some(px) = parse_px(tok) {
            lengths.push(px);
        }
        // Unrecognised tokens are ignored (forward-compatible).
    }

    if lengths.len() < 2 {
        return None; // x and y offsets are required
    }
    Some(Shadow {
        offset: [lengths[0], lengths[1]],
        blur: lengths.get(2).copied().unwrap_or(0.0),
        spread: lengths.get(3).copied().unwrap_or(0.0),
        color: color.unwrap_or(Color::BLACK),
        inset,
    })
}

/// Parses a pixel length: a bare number or one with a `px` suffix (`"6"`, `"6px"`).
fn parse_px(tok: &str) -> Option<f32> {
    tok.strip_suffix("px").unwrap_or(tok).parse::<f32>().ok()
}

/// Serializes a shadow list to a CSS-style `box_shadow` string — the inverse of
/// [`parse_box_shadow_list`]. Round-trips: parsing the output reproduces the
/// input. Exposed publicly via [`StyleDef::with_box_shadows`].
fn format_box_shadow_list(shadows: &[Shadow]) -> String {
    shadows
        .iter()
        .map(format_one_shadow)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats one shadow as `[inset] <x> <y> [blur] [spread] <#color>`. `blur` is
/// emitted whenever `spread` is non-zero (it's positional), and both are omitted
/// when zero, matching the parser's defaults.
fn format_one_shadow(s: &Shadow) -> String {
    let mut parts: Vec<String> = Vec::new();
    if s.inset {
        parts.push("inset".to_string());
    }
    parts.push(format_px(s.offset[0]));
    parts.push(format_px(s.offset[1]));
    if s.spread != 0.0 {
        parts.push(format_px(s.blur));
        parts.push(format_px(s.spread));
    } else if s.blur != 0.0 {
        parts.push(format_px(s.blur));
    }
    parts.push(color_to_hex(s.color));
    parts.join(" ")
}

/// Formats a pixel length minimally: whole numbers without a decimal point.
fn format_px(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Formats a [`Color`] as `#RRGGBB` (opaque) or `#RRGGBBAA`. Inverse of
/// [`parse_hex_color`].
fn color_to_hex(c: Color) -> String {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [r, g, b, a] = c.to_linear_rgba();
    let (r, g, b, a) = (to_u8(r), to_u8(g), to_u8(b), to_u8(a));
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// Parses a hex color string to a [`Color`].
///
/// Returns magenta (`#ff00ff`) for invalid formats as a visible error indicator.
fn parse_hex_color(hex: &str) -> Color {
    let hex = hex.trim_start_matches('#');

    match hex.len() {
        // #RGB format
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).unwrap_or(255);
            let g = u8::from_str_radix(&hex[1..2], 16).unwrap_or(0);
            let b = u8::from_str_radix(&hex[2..3], 16).unwrap_or(255);
            // Expand 4-bit to 8-bit: 0xF -> 0xFF
            Color::linear(
                (r * 17) as f32 / 255.0,
                (g * 17) as f32 / 255.0,
                (b * 17) as f32 / 255.0,
                1.0,
            )
        }
        // #RRGGBB format
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(255);
            let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
            let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(255);
            Color::linear(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
        }
        // #RRGGBBAA format
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(255);
            let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
            let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(255);
            let a = u8::from_str_radix(&hex[6..8], 16).unwrap_or(255);
            Color::linear(
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
                a as f32 / 255.0,
            )
        }
        // Invalid format - return magenta as error indicator
        _ => Color::linear(1.0, 0.0, 1.0, 1.0),
    }
}

/// A spacing or radius value in a theme file: a step on the design's scale,
/// written as its name (`"md"`), or an exact measure in pixels (`12.0`).
///
/// A step resolves against whatever tokens the view tree holds, so a theme
/// written in steps follows a density or scale change; a number is fixed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum ScaleValue {
    /// An exact measure in logical pixels.
    Px(f32),
    /// A step name: `none`, `xs`, `sm`, `md`, `lg`, `xl`, `xxl` for spacing;
    /// `none`, `sm`, `md`, `lg`, `xl`, `full` for radii.
    Step(String),
}

impl ScaleValue {
    /// The spacing this value names, or `None` (with a warning naming
    /// `field`) when the name is not a spacing step.
    pub fn space(&self, field: &str) -> Option<Space> {
        match self {
            ScaleValue::Px(px) => Some(Space::Px(*px)),
            ScaleValue::Step(name) => match name.trim().to_lowercase().as_str() {
                "none" => Some(Space::None),
                "xs" => Some(Space::Xs),
                "sm" => Some(Space::Sm),
                "md" => Some(Space::Md),
                "lg" => Some(Space::Lg),
                "xl" => Some(Space::Xl),
                "xxl" => Some(Space::Xxl),
                _ => {
                    tracing::warn!(
                        field,
                        step = name.as_str(),
                        "not a spacing step (none, xs, sm, md, lg, xl, xxl); ignored"
                    );
                    None
                }
            },
        }
    }

    /// The radius this value names, or `None` (with a warning naming
    /// `field`) when the name is not a radius step.
    pub fn radius(&self, field: &str) -> Option<Radius> {
        match self {
            ScaleValue::Px(px) => Some(Radius::Px(*px)),
            ScaleValue::Step(name) => match name.trim().to_lowercase().as_str() {
                "none" => Some(Radius::None),
                "sm" => Some(Radius::Sm),
                "md" => Some(Radius::Md),
                "lg" => Some(Radius::Lg),
                "xl" => Some(Radius::Xl),
                "full" => Some(Radius::Full),
                _ => {
                    tracing::warn!(
                        field,
                        step = name.as_str(),
                        "not a radius step (none, sm, md, lg, xl, full); ignored"
                    );
                    None
                }
            },
        }
    }
}

/// Converts four values with `f`, or `None` if any of them fails.
fn each<T>(values: &[ScaleValue; 4], f: impl Fn(&ScaleValue) -> Option<T>) -> Option<[T; 4]> {
    let [a, b, c, d] = values;
    Some([f(a)?, f(b)?, f(c)?, f(d)?])
}

/// Parses a dimension string to a [`Dimension`].
///
/// Supported formats:
/// - `"100px"` or `"100"` -> `Dimension::Px(100.0)`
/// - `"50%"` -> `Dimension::Percent(50.0)`
/// - `"min-content"` -> `Dimension::MinContent`
/// - `"max-content"` -> `Dimension::MaxContent`
/// - `"fit-content"` -> `Dimension::FitContent`
/// - `"auto"` -> `Dimension::Auto`
fn parse_dimension(s: &str) -> Dimension {
    let s = s.trim().to_lowercase();

    match s.as_str() {
        "auto" => return Dimension::Auto,
        "min-content" => return Dimension::MinContent,
        "max-content" => return Dimension::MaxContent,
        "fit-content" => return Dimension::FitContent,
        _ => {}
    }

    if let Some(percent) = s.strip_suffix('%')
        && let Ok(value) = percent.trim().parse::<f32>()
    {
        return Dimension::Percent(value);
    }

    // Try parsing as pixels (with or without "px" suffix)
    let px_str = s.strip_suffix("px").unwrap_or(&s);
    if let Ok(value) = px_str.trim().parse::<f32>() {
        return Dimension::Px(value);
    }

    Dimension::Auto
}

/// Parses a flex direction string.
fn parse_flex_direction(s: &str) -> FlexDirection {
    match s.trim().to_lowercase().as_str() {
        "row" => FlexDirection::Row,
        "column" | "col" => FlexDirection::Column,
        "row-reverse" | "rowreverse" => FlexDirection::RowReverse,
        "column-reverse" | "columnreverse" | "col-reverse" => FlexDirection::ColumnReverse,
        _ => FlexDirection::Row,
    }
}

/// Parses a flex wrap string.
fn parse_flex_wrap(s: &str) -> FlexWrap {
    match s.trim().to_lowercase().as_str() {
        "nowrap" | "no-wrap" => FlexWrap::NoWrap,
        "wrap" => FlexWrap::Wrap,
        "wrap-reverse" | "wrapreverse" => FlexWrap::WrapReverse,
        "balance" | "wrap balance" => FlexWrap::Balance,
        "balance-reverse" | "balancereverse" | "wrap-reverse balance" => FlexWrap::BalanceReverse,
        _ => FlexWrap::NoWrap,
    }
}

/// Parses a justify-content string.
fn parse_justify_content(s: &str) -> JustifyContent {
    match s.trim().to_lowercase().replace(['-', '_'], "").as_str() {
        "start" | "flexstart" => JustifyContent::Start,
        "end" | "flexend" => JustifyContent::End,
        "center" => JustifyContent::Center,
        "spacebetween" => JustifyContent::SpaceBetween,
        "spacearound" => JustifyContent::SpaceAround,
        "spaceevenly" => JustifyContent::SpaceEvenly,
        _ => JustifyContent::Start,
    }
}

/// Parses an align-items string.
fn parse_align_items(s: &str) -> AlignItems {
    match s.trim().to_lowercase().replace(['-', '_'], "").as_str() {
        "stretch" => AlignItems::Stretch,
        "start" | "flexstart" => AlignItems::Start,
        "end" | "flexend" => AlignItems::End,
        "center" => AlignItems::Center,
        _ => AlignItems::Stretch,
    }
}

/// Parses an align-self string; `auto` follows the parent's align-items.
fn parse_align_self(s: &str) -> Option<AlignItems> {
    (s.trim().to_lowercase() != "auto").then(|| parse_align_items(s))
}

/// Parses an align-content string; CSS `normal` is stretch.
fn parse_align_content(s: &str) -> AlignContent {
    match s.trim().to_lowercase().replace(['-', '_'], "").as_str() {
        "stretch" | "normal" => AlignContent::Stretch,
        "start" | "flexstart" => AlignContent::Start,
        "end" | "flexend" => AlignContent::End,
        "center" => AlignContent::Center,
        "spacebetween" => AlignContent::SpaceBetween,
        "spacearound" => AlignContent::SpaceAround,
        "spaceevenly" => AlignContent::SpaceEvenly,
        _ => AlignContent::Stretch,
    }
}

/// Parses a display string: `"grid"` selects grid layout, anything else flex.
fn parse_display(s: &str) -> Display {
    match s.trim().to_lowercase().as_str() {
        "grid" => Display::Grid,
        _ => Display::Flex,
    }
}

/// Parses a grid-auto-flow string.
fn parse_grid_auto_flow(s: &str) -> GridAutoFlow {
    match s.trim().to_lowercase().as_str() {
        "column" | "col" => GridAutoFlow::Column,
        _ => GridAutoFlow::Row,
    }
}

/// Parses a CSS grid track list (space-separated tracks, function arguments
/// kept together). Unparseable tracks are skipped so a single typo degrades
/// to fewer tracks rather than dropping the whole template.
fn parse_track_list(spec: &str) -> Vec<GridTrack> {
    let spec = spec.to_lowercase();
    split_outside_parens(&spec, char::is_whitespace)
        .into_iter()
        .filter_map(parse_track)
        .collect()
}

/// Splits `s` at characters matching `at`, ignoring matches inside
/// parentheses so function arguments stay intact. Empty pieces are dropped.
fn split_outside_parens(s: &str, at: impl Fn(char) -> bool) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 && at(c) => {
                if start < i {
                    pieces.push(&s[start..i]);
                }
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    if start < s.len() {
        pieces.push(&s[start..]);
    }
    pieces
}

/// Returns the argument text of `name(args)`, or `None` if `s` is not a call
/// to that function. Expects lowercased input.
fn strip_function<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    s.strip_prefix(name)?
        .trim_start()
        .strip_prefix('(')?
        .strip_suffix(')')
}

/// Parses one track, including `repeat(...)`. Expects lowercased input.
fn parse_track(token: &str) -> Option<GridTrack> {
    let token = token.trim();
    if let Some(args) = strip_function(token, "repeat") {
        // The count never contains commas or parens, so the first comma
        // separates it from the track list.
        let (count, tracks) = args.split_once(',')?;
        let count = parse_repeat_count(count)?;
        // A repeat inside a repeat is not valid CSS. The conversion layer
        // would drop it (asserting in debug builds); rejecting it here keeps
        // hot-reloaded theme files from ever reaching that assertion.
        let tracks: Vec<GridTrack> = split_outside_parens(tracks, char::is_whitespace)
            .into_iter()
            .filter(|t| strip_function(t.trim(), "repeat").is_none())
            .filter_map(parse_track)
            .collect();
        if tracks.is_empty() {
            return None;
        }
        return Some(GridTrack::Repeat { count, tracks });
    }
    if let Some(args) = strip_function(token, "minmax") {
        let (min, max) = args.split_once(',')?;
        let min = parse_track_bound(min)?;
        let max = parse_track_bound(max)?;
        // An fr minimum is not valid CSS; the engine resolves it to `auto`
        // (asserting in debug builds). Coerce here for the same reason as
        // nested repeat above.
        let min = match min {
            TrackBound::Fr(_) => TrackBound::Auto,
            other => other,
        };
        return Some(GridTrack::MinMax { min, max });
    }
    if let Some(args) = strip_function(token, "fit-content") {
        return parse_px(args.trim()).map(GridTrack::FitContent);
    }
    Some(match parse_track_bound(token)? {
        TrackBound::Auto => GridTrack::Auto,
        TrackBound::Px(px) => GridTrack::Px(px),
        TrackBound::Percent(p) => GridTrack::Percent(p),
        TrackBound::Fr(fr) => GridTrack::Fr(fr),
        TrackBound::MinContent => GridTrack::MinContent,
        TrackBound::MaxContent => GridTrack::MaxContent,
    })
}

/// Parses a scalar track size (the vocabulary allowed inside `minmax()`).
/// Expects lowercased input.
fn parse_track_bound(token: &str) -> Option<TrackBound> {
    let token = token.trim();
    match token {
        "auto" => return Some(TrackBound::Auto),
        "min-content" => return Some(TrackBound::MinContent),
        "max-content" => return Some(TrackBound::MaxContent),
        _ => {}
    }
    if let Some(percent) = token.strip_suffix('%') {
        return percent.parse::<f32>().ok().map(TrackBound::Percent);
    }
    if let Some(fr) = token.strip_suffix("fr") {
        return fr.parse::<f32>().ok().map(TrackBound::Fr);
    }
    parse_px(token).map(TrackBound::Px)
}

/// Parses the `repeat()` count argument: a number, `auto-fill`, or `auto-fit`.
/// Expects lowercased input.
fn parse_repeat_count(s: &str) -> Option<RepeatCount> {
    match s.trim() {
        "auto-fill" => Some(RepeatCount::AutoFill),
        "auto-fit" => Some(RepeatCount::AutoFit),
        n => n.parse::<u16>().ok().map(RepeatCount::Count),
    }
}

/// Parses CSS grid-line placement: `auto`, `span N`, `L`, `L / span N`,
/// `L / E`. Lines are 1-based and may be negative (counting from the end).
/// Invalid input resolves to auto-placement.
fn parse_grid_placement(s: &str) -> GridPlacement {
    let s = s.trim().to_lowercase();
    match s.split_once('/') {
        None => {
            if let Some(span) = s.strip_prefix("span") {
                span.trim()
                    .parse::<u16>()
                    .map(GridPlacement::Span)
                    .unwrap_or_default()
            } else {
                s.parse::<i16>()
                    .map(GridPlacement::Line)
                    .unwrap_or_default()
            }
        }
        Some((start, end)) => {
            let Ok(start) = start.trim().parse::<i16>() else {
                return GridPlacement::Auto;
            };
            if let Some(span) = end.trim().strip_prefix("span") {
                span.trim()
                    .parse::<u16>()
                    .map(|n| GridPlacement::LineSpan(start, n))
                    .unwrap_or_default()
            } else {
                end.trim()
                    .parse::<i16>()
                    .map(|e| GridPlacement::LineRange(start, e))
                    .unwrap_or_default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== ThemeFile Tests ====================

    #[test]
    fn test_theme_file_parses_valid_toml() {
        let toml = r##"
            [colors]
            primary = "#3498db"
            secondary = "#2ecc71"
            background = "#1a1a2e"
            surface = "#16213e"
            text = "#ffffff"
            error = "#e74c3c"

            [styles.button]
            background = "$primary"
            corner_radius = 8.0
        "##;

        let theme = ThemeFile::from_toml(toml).unwrap();
        assert_eq!(theme.colors.primary, "#3498db");
        assert!(theme.styles.contains_key("button"));
    }

    #[test]
    fn test_theme_file_rejects_invalid_toml() {
        let toml = "this is not valid toml {{{";
        let result = ThemeFile::from_toml(toml);
        assert!(result.is_err());
    }

    #[test]
    fn test_theme_file_empty_is_valid() {
        let theme = ThemeFile::from_toml("").unwrap();
        assert!(theme.styles.is_empty());
    }

    #[test]
    fn test_theme_file_get_style() {
        let toml = r##"
            [colors]
            primary = "#ff0000"

            [styles.card]
            corner_radius = 12.0
        "##;

        let theme = ThemeFile::from_toml(toml).unwrap();
        let style = theme.get_style("card");
        assert!(style.is_some());
        assert_eq!(style.unwrap().corner_radii_px(), [12.0; 4]);
    }

    #[test]
    fn test_theme_file_get_style_nonexistent() {
        let theme = ThemeFile::new();
        assert!(theme.get_style("nonexistent").is_none());
    }

    #[test]
    fn test_theme_file_style_names() {
        let toml = r##"
            [styles.button]
            corner_radius = 8.0

            [styles.card]
            corner_radius = 12.0
        "##;

        let theme = ThemeFile::from_toml(toml).unwrap();
        let names: Vec<_> = theme.style_names().collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"button"));
        assert!(names.contains(&"card"));
    }

    #[test]
    fn test_theme_file_roundtrip() {
        let toml = r##"
            [colors]
            primary = "#ff0000"

            [styles.test]
            corner_radius = 8.0
        "##;

        let theme = ThemeFile::from_toml(toml).unwrap();
        let serialized = theme.to_toml().unwrap();
        let reparsed = ThemeFile::from_toml(&serialized).unwrap();

        assert_eq!(theme.colors.primary, reparsed.colors.primary);
    }

    // ==================== ColorPalette Tests ====================

    #[test]
    fn test_color_palette_default_values() {
        let palette = ColorPalette::default();
        assert_eq!(palette.primary, "#3498db");
        assert_eq!(palette.secondary, "#2ecc71");
        assert_eq!(palette.error, "#e74c3c");
    }

    #[test]
    fn test_color_palette_resolve_palette_reference() {
        let palette = ColorPalette {
            primary: "#ff0000".to_string(),
            ..Default::default()
        };

        assert_eq!(palette.resolve("$primary"), "#ff0000");
    }

    #[test]
    fn test_color_palette_resolve_custom_reference() {
        let mut palette = ColorPalette::default();
        palette
            .custom
            .insert("accent".to_string(), "#9b59b6".to_string());

        assert_eq!(palette.resolve("$accent"), "#9b59b6");
    }

    #[test]
    fn test_color_palette_resolve_unknown_returns_magenta() {
        let palette = ColorPalette::default();
        assert_eq!(palette.resolve("$nonexistent"), "#ff00ff");
    }

    #[test]
    fn test_color_palette_resolve_hex_passthrough() {
        let palette = ColorPalette::default();
        assert_eq!(palette.resolve("#00ff00"), "#00ff00");
    }

    // ==================== Color Parsing Tests ====================

    #[test]
    fn test_parse_hex_color_rgb() {
        let color = parse_hex_color("#f00");
        assert!((color.linear_r() - 1.0).abs() < 0.01);
        assert!((color.linear_g() - 0.0).abs() < 0.01);
        assert!((color.linear_b() - 0.0).abs() < 0.01);
        assert!((color.alpha() - 1.0).abs() < 0.01);
    }

    #[test]
    fn test_parse_hex_color_rrggbb() {
        let color = parse_hex_color("#00ff00");
        assert!((color.linear_r() - 0.0).abs() < 0.01);
        assert!((color.linear_g() - 1.0).abs() < 0.01);
        assert!((color.linear_b() - 0.0).abs() < 0.01);
    }

    #[test]
    fn test_parse_hex_color_rrggbbaa() {
        let color = parse_hex_color("#ff000080");
        assert!((color.linear_r() - 1.0).abs() < 0.01);
        assert!((color.alpha() - 0.5).abs() < 0.02);
    }

    #[test]
    fn test_parse_hex_color_invalid_returns_magenta() {
        let color = parse_hex_color("invalid");
        assert!((color.linear_r() - 1.0).abs() < 0.01);
        assert!((color.linear_g() - 0.0).abs() < 0.01);
        assert!((color.linear_b() - 1.0).abs() < 0.01);
    }

    #[test]
    fn test_resolve_color_with_palette() {
        let palette = ColorPalette {
            primary: "#ff0000".to_string(),
            ..Default::default()
        };

        let color = resolve_color("$primary", &palette);
        assert!((color.linear_r() - 1.0).abs() < 0.01);
    }

    // ==================== Dimension Parsing Tests ====================

    #[test]
    fn test_parse_dimension_px() {
        assert!(matches!(parse_dimension("100px"), Dimension::Px(v) if (v - 100.0).abs() < 0.01));
    }

    #[test]
    fn test_parse_dimension_px_no_suffix() {
        assert!(matches!(parse_dimension("50"), Dimension::Px(v) if (v - 50.0).abs() < 0.01));
    }

    #[test]
    fn test_parse_dimension_percent() {
        assert!(matches!(parse_dimension("75%"), Dimension::Percent(v) if (v - 75.0).abs() < 0.01));
    }

    #[test]
    fn test_parse_dimension_auto() {
        assert!(matches!(parse_dimension("auto"), Dimension::Auto));
        assert!(matches!(parse_dimension("AUTO"), Dimension::Auto));
    }

    #[test]
    fn test_parse_dimension_intrinsic() {
        assert_eq!(parse_dimension("min-content"), Dimension::MinContent);
        assert_eq!(parse_dimension("MAX-CONTENT"), Dimension::MaxContent);
        assert_eq!(parse_dimension(" fit-content "), Dimension::FitContent);
    }

    #[test]
    fn test_parse_dimension_invalid() {
        assert!(matches!(parse_dimension("invalid"), Dimension::Auto));
    }

    // ==================== FlexDirection Parsing Tests ====================

    #[test]
    fn test_parse_flex_direction_row() {
        assert!(matches!(parse_flex_direction("row"), FlexDirection::Row));
    }

    #[test]
    fn test_parse_flex_wrap() {
        assert_eq!(parse_flex_wrap("nowrap"), FlexWrap::NoWrap);
        assert_eq!(parse_flex_wrap("wrap"), FlexWrap::Wrap);
        assert_eq!(parse_flex_wrap("wrap-reverse"), FlexWrap::WrapReverse);
        assert_eq!(parse_flex_wrap("balance"), FlexWrap::Balance);
        assert_eq!(parse_flex_wrap("wrap balance"), FlexWrap::Balance);
        assert_eq!(parse_flex_wrap("balance-reverse"), FlexWrap::BalanceReverse);
        assert_eq!(parse_flex_wrap("unknown"), FlexWrap::NoWrap);
    }

    #[test]
    fn test_parse_flex_direction_column() {
        assert!(matches!(
            parse_flex_direction("column"),
            FlexDirection::Column
        ));
        assert!(matches!(parse_flex_direction("col"), FlexDirection::Column));
    }

    #[test]
    fn test_parse_flex_direction_row_reverse() {
        assert!(matches!(
            parse_flex_direction("row-reverse"),
            FlexDirection::RowReverse
        ));
    }

    #[test]
    fn test_parse_flex_direction_column_reverse() {
        assert!(matches!(
            parse_flex_direction("column-reverse"),
            FlexDirection::ColumnReverse
        ));
    }

    // ==================== JustifyContent Parsing Tests ====================

    #[test]
    fn test_parse_justify_content_variants() {
        assert!(matches!(
            parse_justify_content("start"),
            JustifyContent::Start
        ));
        assert!(matches!(parse_justify_content("end"), JustifyContent::End));
        assert!(matches!(
            parse_justify_content("center"),
            JustifyContent::Center
        ));
        assert!(matches!(
            parse_justify_content("space-between"),
            JustifyContent::SpaceBetween
        ));
        assert!(matches!(
            parse_justify_content("space-around"),
            JustifyContent::SpaceAround
        ));
        assert!(matches!(
            parse_justify_content("space-evenly"),
            JustifyContent::SpaceEvenly
        ));
    }

    // ==================== AlignItems Parsing Tests ====================

    #[test]
    fn test_parse_align_items_variants() {
        assert!(matches!(parse_align_items("stretch"), AlignItems::Stretch));
        assert!(matches!(parse_align_items("start"), AlignItems::Start));
        assert!(matches!(parse_align_items("end"), AlignItems::End));
        assert!(matches!(parse_align_items("center"), AlignItems::Center));
    }

    #[test]
    fn test_parse_align_self_variants() {
        assert_eq!(parse_align_self("auto"), None);
        assert_eq!(parse_align_self("stretch"), Some(AlignItems::Stretch));
        assert_eq!(parse_align_self("flex-end"), Some(AlignItems::End));
        assert_eq!(parse_align_self("center"), Some(AlignItems::Center));
    }

    #[test]
    fn test_parse_align_content_variants() {
        assert_eq!(parse_align_content("stretch"), AlignContent::Stretch);
        assert_eq!(parse_align_content("normal"), AlignContent::Stretch);
        assert_eq!(parse_align_content("start"), AlignContent::Start);
        assert_eq!(parse_align_content("flex-end"), AlignContent::End);
        assert_eq!(parse_align_content("center"), AlignContent::Center);
        assert_eq!(
            parse_align_content("space-between"),
            AlignContent::SpaceBetween
        );
        assert_eq!(
            parse_align_content("space-around"),
            AlignContent::SpaceAround
        );
        assert_eq!(
            parse_align_content("space-evenly"),
            AlignContent::SpaceEvenly
        );
    }

    // ==================== Grid Parsing Tests ====================

    #[test]
    fn test_parse_track_list_scalar_vocabulary() {
        let tracks =
            parse_track_list("auto 240px 50% 1.5fr min-content max-content fit-content(200px)");
        assert_eq!(
            tracks,
            vec![
                GridTrack::Auto,
                GridTrack::Px(240.0),
                GridTrack::Percent(50.0),
                GridTrack::Fr(1.5),
                GridTrack::MinContent,
                GridTrack::MaxContent,
                GridTrack::FitContent(200.0),
            ]
        );
    }

    #[test]
    fn test_parse_track_list_bare_numbers_are_px() {
        assert_eq!(
            parse_track_list("240 1fr"),
            vec![GridTrack::Px(240.0), GridTrack::Fr(1.0)]
        );
    }

    #[test]
    fn test_parse_track_list_auto_fill_card_grid() {
        let tracks = parse_track_list("repeat(auto-fill, minmax(280px, 1fr))");
        assert_eq!(
            tracks,
            vec![GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(280.0),
                    TrackBound::Fr(1.0)
                )],
            )]
        );
    }

    #[test]
    fn test_parse_track_list_exact_repeat_with_multiple_tracks() {
        let tracks = parse_track_list("repeat(3, 100px 1fr) auto");
        assert_eq!(
            tracks,
            vec![
                GridTrack::repeat(3u16, vec![GridTrack::Px(100.0), GridTrack::Fr(1.0)]),
                GridTrack::Auto,
            ]
        );
    }

    #[test]
    fn test_parse_track_list_skips_malformed_tracks() {
        assert_eq!(
            parse_track_list("garbage 1fr bogus(3)"),
            vec![GridTrack::Fr(1.0)]
        );
    }

    #[test]
    fn test_parse_track_coerces_fr_minimum_to_auto() {
        // An fr minimum is invalid CSS; the parser applies the engine's
        // release-mode coercion so debug builds never hit the assertion.
        assert_eq!(
            parse_track_list("minmax(1fr, 280px)"),
            vec![GridTrack::minmax(TrackBound::Auto, TrackBound::Px(280.0))]
        );
    }

    #[test]
    fn test_parse_track_rejects_nested_repeat() {
        // The inner repeat is dropped; the surviving track is kept.
        assert_eq!(
            parse_track_list("repeat(2, repeat(2, 1fr) 100px)"),
            vec![GridTrack::repeat(2u16, vec![GridTrack::Px(100.0)])]
        );
        // A repeat with nothing valid left is dropped entirely.
        assert!(parse_track_list("repeat(2, repeat(2, 1fr))").is_empty());
    }

    #[test]
    fn test_parse_grid_placement_forms() {
        assert_eq!(parse_grid_placement("auto"), GridPlacement::Auto);
        assert_eq!(parse_grid_placement("span 2"), GridPlacement::Span(2));
        assert_eq!(parse_grid_placement("3"), GridPlacement::Line(3));
        assert_eq!(parse_grid_placement("-1"), GridPlacement::Line(-1));
        assert_eq!(
            parse_grid_placement("2 / 4"),
            GridPlacement::LineRange(2, 4)
        );
        assert_eq!(
            parse_grid_placement("2 / span 3"),
            GridPlacement::LineSpan(2, 3)
        );
        assert_eq!(parse_grid_placement("nonsense"), GridPlacement::Auto);
        assert_eq!(parse_grid_placement("x / y"), GridPlacement::Auto);
    }

    #[test]
    fn test_style_def_grid_columns_promotes_to_grid() {
        let def = StyleDef {
            grid_columns: Some("repeat(auto-fill, minmax(280px, 1fr))".to_string()),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());

        assert_eq!(style.display, Display::Grid);
        assert_eq!(
            style.grid_template_columns(),
            &[GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(280.0),
                    TrackBound::Fr(1.0)
                )],
            )]
        );
    }

    #[test]
    fn test_style_def_explicit_display_grid() {
        // Purely implicit grid: display alone switches the algorithm.
        let def = StyleDef {
            display: Some("grid".to_string()),
            grid_auto_rows: Some("120px".to_string()),
            grid_auto_flow: Some("column".to_string()),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());

        assert_eq!(style.display, Display::Grid);
        assert_eq!(style.grid_auto_rows_tracks(), &[GridTrack::Px(120.0)]);
        assert_eq!(style.grid_auto_flow_value(), GridAutoFlow::Column);
    }

    #[test]
    fn test_style_def_placement_does_not_promote() {
        // Placement describes the child's slot in its parent; the child
        // itself stays flex, as with the Style builders.
        let def = StyleDef {
            grid_column: Some("span 2".to_string()),
            grid_row: Some("1 / 3".to_string()),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());

        assert_eq!(style.display, Display::Flex);
        assert_eq!(style.grid_column_placement(), GridPlacement::Span(2));
        assert_eq!(style.grid_row_placement(), GridPlacement::LineRange(1, 3));
    }

    #[test]
    fn test_style_def_per_axis_gaps() {
        let def = StyleDef {
            gap: Some(ScaleValue::Px(16.0)),
            row_gap: Some(ScaleValue::Px(24.0)),
            column_gap: Some(ScaleValue::Px(8.0)),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());

        assert_eq!(style.gap_px(), 16.0);
        assert_eq!(style.row_gap_px(), 24.0);
        assert_eq!(style.column_gap_px(), 8.0);
    }

    #[test]
    fn steps_are_names_and_measures_are_numbers() {
        let toml = r##"
            [styles.card]
            gap = "md"
            row_gap = "xl"
            padding_trbl = ["sm", 12.0, "lg", "xxl"]
            corner_radius = "full"

            [styles.chip]
            corner_radii = ["none", "sm", 3.0, "LG"]
            padding = 6.0
        "##;
        let theme = ThemeFile::from_toml(toml).unwrap();

        let card = theme.get_style("card").unwrap();
        assert_eq!(card.gap_step(), Space::Md);
        assert_eq!(card.row_gap_step(), Some(Space::Xl));
        assert_eq!(
            card.padding_steps(),
            [Space::Sm, Space::Px(12.0), Space::Lg, Space::Xxl]
        );
        assert_eq!(card.corner_radius_steps(), [Radius::Full; 4]);

        let chip = theme.get_style("chip").unwrap();
        assert_eq!(
            chip.corner_radius_steps(),
            [Radius::None, Radius::Sm, Radius::Px(3.0), Radius::Lg],
            "names are case-insensitive"
        );
        assert_eq!(chip.padding_steps(), [Space::Px(6.0); 4]);
    }

    #[test]
    fn an_unknown_step_leaves_the_property_unset() {
        let toml = r##"
            [styles.card]
            gap = "huge"
            corner_radius = "xxl"
            padding_trbl = ["md", "md", "roomy", "md"]
        "##;
        let theme = ThemeFile::from_toml(toml).unwrap();
        let card = theme.get_style("card").unwrap();
        let unset = Style::new();
        assert_eq!(card.gap_step(), unset.gap_step());
        assert_eq!(card.corner_radius_steps(), unset.corner_radius_steps());
        assert_eq!(
            card.padding_steps(),
            unset.padding_steps(),
            "one bad side drops the whole four-value property"
        );
    }

    #[test]
    fn scale_values_round_trip_through_toml() {
        let def = StyleDef {
            gap: Some(ScaleValue::Step("lg".into())),
            corner_radii: Some([
                ScaleValue::Px(2.0),
                ScaleValue::Step("md".into()),
                ScaleValue::Px(0.0),
                ScaleValue::Step("full".into()),
            ]),
            ..Default::default()
        };
        let text = toml::to_string(&def).unwrap();
        let back: StyleDef = toml::from_str(&text).unwrap();
        assert_eq!(back.gap, def.gap);
        assert_eq!(back.corner_radii, def.corner_radii);
    }

    #[test]
    fn test_grid_toml_end_to_end() {
        let toml = r##"
            [styles.gallery]
            grid_columns = "repeat(auto-fill, minmax(280px, 1fr))"
            grid_auto_rows = "120px"
            gap = 16.0

            [styles.hero]
            grid_column = "span 2"
        "##;
        let theme = ThemeFile::from_toml(toml).unwrap();

        let gallery = theme.get_style("gallery").unwrap();
        assert_eq!(gallery.display, Display::Grid);
        assert_eq!(gallery.grid_template_columns().len(), 1);
        assert_eq!(gallery.grid_auto_rows_tracks(), &[GridTrack::Px(120.0)]);

        let hero = theme.get_style("hero").unwrap();
        assert_eq!(hero.display, Display::Flex);
        assert_eq!(hero.grid_column_placement(), GridPlacement::Span(2));
    }

    #[test]
    fn test_track_list_round_trips_through_display_syntax() {
        // The Display impls emit CSS grid syntax; parsing their output
        // reproduces the tracks, so themes can be written from live styles.
        let tracks = vec![
            GridTrack::Px(240.0),
            GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(280.0),
                    TrackBound::Fr(1.0),
                )],
            ),
            GridTrack::FitContent(200.0),
            GridTrack::MinContent,
        ];
        let css = tracks
            .iter()
            .map(|t| t.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(parse_track_list(&css), tracks);
    }

    // ==================== StyleDef Tests ====================

    #[test]
    fn test_style_def_to_style_applies_corner_radius() {
        let def = StyleDef {
            corner_radius: Some(ScaleValue::Px(12.0)),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.corner_radii_px(), [12.0; 4]);
    }

    #[test]
    fn test_style_def_to_style_applies_corner_radii() {
        let def = StyleDef {
            corner_radii: Some([
                ScaleValue::Px(1.0),
                ScaleValue::Px(2.0),
                ScaleValue::Px(3.0),
                ScaleValue::Px(4.0),
            ]),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.corner_radii_px(), [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn test_style_def_to_style_applies_background() {
        let def = StyleDef {
            background: Some("#ff0000".to_string()),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!((style.background.linear_r() - 1.0).abs() < 0.01);
    }

    #[test]
    fn test_style_def_to_style_applies_padding() {
        let def = StyleDef {
            padding: Some(ScaleValue::Px(16.0)),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.padding_px(), [16.0; 4]);
    }

    #[test]
    fn test_style_def_to_style_applies_padding_trbl() {
        let def = StyleDef {
            padding_trbl: Some([
                ScaleValue::Px(10.0),
                ScaleValue::Px(20.0),
                ScaleValue::Px(30.0),
                ScaleValue::Px(40.0),
            ]),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.padding_px(), [10.0, 20.0, 30.0, 40.0]);
    }

    #[test]
    fn test_style_def_to_style_applies_dimensions() {
        let def = StyleDef {
            width: Some("100px".to_string()),
            height: Some("50%".to_string()),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!(matches!(style.width, Dimension::Px(v) if (v - 100.0).abs() < 0.01));
        assert!(matches!(style.height, Dimension::Percent(v) if (v - 50.0).abs() < 0.01));
    }

    #[test]
    fn test_style_def_to_style_applies_shadow() {
        let def = StyleDef {
            shadow_softness: Some(16.0),
            shadow_color: Some("#00000080".to_string()),
            shadow_offset: Some([4.0, 8.0]),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.box_shadows().len(), 1);
        let shadow = style.box_shadows()[0];
        assert!((shadow.blur - 16.0).abs() < 0.01);
        assert!((shadow.color.alpha() - 0.5).abs() < 0.02);
        assert_eq!(shadow.offset, [4.0, 8.0]);
    }

    #[test]
    fn test_box_shadow_list_stacked_outer_and_inset() {
        let def = StyleDef {
            box_shadow: Some("0 6px 8px #0000004d, inset 0 4px 8px 4px #001131cc".to_string()),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());

        assert_eq!(style.box_shadows().len(), 2);

        let outer = style.box_shadows()[0];
        assert!(!outer.inset);
        assert_eq!(outer.offset, [0.0, 6.0]);
        assert!((outer.blur - 8.0).abs() < 0.01);
        assert_eq!(outer.spread, 0.0);
        assert!((outer.color.alpha() - 0.3).abs() < 0.02); // 0x4d ≈ 0.30

        let inset = style.box_shadows()[1];
        assert!(inset.inset);
        assert_eq!(inset.offset, [0.0, 4.0]);
        assert!((inset.blur - 8.0).abs() < 0.01);
        assert!((inset.spread - 4.0).abs() < 0.01);
    }

    #[test]
    fn test_box_shadow_resolves_palette_and_px_suffix() {
        // `px` suffixes and a `$palette` colour reference both resolve.
        let def = StyleDef {
            box_shadow: Some("0px 8px 12px $error".to_string()),
            ..Default::default()
        };
        let palette = ColorPalette {
            error: "#ff0000ff".to_string(),
            ..Default::default()
        };
        let style = def.to_style(&palette);
        assert_eq!(style.box_shadows().len(), 1);
        let s = style.box_shadows()[0];
        assert_eq!(s.offset, [0.0, 8.0]);
        assert!((s.blur - 12.0).abs() < 0.01);
        assert!((s.color.linear_r() - 1.0).abs() < 0.01 && s.color.linear_g() < 0.01); // $error → red
    }

    #[test]
    fn test_box_shadow_takes_precedence_over_single_shadow() {
        let def = StyleDef {
            box_shadow: Some("0 2px 4px #000000ff".to_string()),
            shadow_softness: Some(99.0),
            shadow_offset: Some([50.0, 50.0]),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());
        // The list wins; the single-shadow shorthand is ignored.
        assert_eq!(style.box_shadows().len(), 1);
        assert_eq!(style.box_shadows()[0].offset, [0.0, 2.0]);
        assert!((style.box_shadows()[0].blur - 4.0).abs() < 0.01);
    }

    #[test]
    fn test_box_shadow_skips_malformed_entries() {
        // First entry lacks the required two offsets; it is skipped, the rest kept.
        let def = StyleDef {
            box_shadow: Some("garbage, 0 4px #000000ff".to_string()),
            ..Default::default()
        };
        let style = def.to_style(&ColorPalette::default());
        assert_eq!(style.box_shadows().len(), 1);
        assert_eq!(style.box_shadows()[0].offset, [0.0, 4.0]);
    }

    #[test]
    fn test_box_shadow_round_trips() {
        // Load -> save -> load is lossless, through the public surface.
        let palette = ColorPalette::default();
        let original = "inset 0 4px 8px 4px #001131cc, 0 6px 8px #0000004d";
        let parsed = parse_box_shadow_list(original, &palette);

        // Save direction: shadows -> StyleDef.box_shadow string.
        let def = StyleDef::new().with_box_shadows(&parsed);
        assert_eq!(
            def.box_shadow.as_deref(),
            Some("inset 0 4 8 4 #001131cc, 0 6 8 #0000004d")
        );

        // Load it back: identical shadows.
        assert_eq!(def.to_style(&palette).box_shadows(), parsed.as_slice());
    }

    #[test]
    fn test_with_box_shadows_empty_clears() {
        assert!(StyleDef::new().with_box_shadows(&[]).box_shadow.is_none());
    }

    #[test]
    fn test_format_box_shadow_omits_zero_blur_and_spread() {
        let shadows = vec![Shadow {
            offset: [0.0, 4.0],
            blur: 0.0,
            spread: 0.0,
            color: parse_hex_color("#000000ff"),
            inset: false,
        }];
        // Opaque colour drops its alpha; zero blur/spread are omitted.
        assert_eq!(format_box_shadow_list(&shadows), "0 4 #000000");
    }

    #[test]
    fn test_style_def_to_style_applies_transforms() {
        let def = StyleDef {
            skew_x: Some(0.3),
            rotation: Some(1.57),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!((style.skew_x - 0.3).abs() < 0.01);
        assert!((style.rotation - 1.57).abs() < 0.01);
    }

    #[test]
    fn test_style_def_to_style_applies_rotation_degrees() {
        let def = StyleDef {
            rotation_degrees: Some(90.0),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!((style.rotation - std::f32::consts::FRAC_PI_2).abs() < 0.01);
    }

    #[test]
    fn test_style_def_to_style_applies_distortion() {
        let def = StyleDef {
            distortion: Some(1.5),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!((style.distortion_val() - 1.5).abs() < 0.01);
    }

    #[test]
    fn test_style_def_to_style_applies_material() {
        let def = StyleDef {
            texture_id: Some(42),
            texture_mix: Some(0.7),
            texture_scale: Some([2.0, 2.0]),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.texture_id().0, 42);
        assert!((style.texture_mix_val() - 0.7).abs() < 0.01);
        assert_eq!(style.texture_scale_val(), [2.0, 2.0]);
    }

    #[test]
    fn test_style_def_to_style_applies_backdrop() {
        let def = StyleDef {
            backdrop: Some(true),
            backdrop_blur: Some(20.0),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!(style.backdrop);
        assert!((style.backdrop_blur - 20.0).abs() < 0.01);
    }

    #[test]
    fn test_style_def_to_style_applies_flex_properties() {
        let def = StyleDef {
            flex_direction: Some("column".to_string()),
            justify_content: Some("center".to_string()),
            align_items: Some("start".to_string()),
            flex_grow: Some(1.0),
            flex_shrink: Some(0.0),
            flex_basis: Some("25%".to_string()),
            gap: Some(ScaleValue::Px(8.0)),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert!(matches!(style.flex_direction, FlexDirection::Column));
        assert!(matches!(style.justify_content, JustifyContent::Center));
        assert!(matches!(style.align_items, AlignItems::Start));
        assert!((style.flex_grow - 1.0).abs() < 0.01);
        assert!((style.flex_shrink - 0.0).abs() < 0.01);
        assert!(matches!(
            style.flex_basis,
            crate::api::Dimension::Percent(p) if (p - 25.0).abs() < 0.01
        ));
        assert!((style.gap_px() - 8.0).abs() < 0.01);
    }

    #[test]
    fn test_style_def_to_style_applies_border() {
        let def = StyleDef {
            border_width: Some(2.0),
            border_color: Some("$error".to_string()),
            ..Default::default()
        };

        let palette = ColorPalette {
            error: "#ff0000".to_string(),
            ..Default::default()
        };
        let style = def.to_style(&palette);

        let (bw, bc) = style.uniform_border().expect("should have uniform border");
        assert!((bw - 2.0).abs() < 0.01);
        assert!((bc.linear_r() - 1.0).abs() < 0.01);
    }
}

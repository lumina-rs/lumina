//! Core Style struct for declarative view styling.

use crate::api::Color;
use crate::api::cursor::CursorStyle;
use crate::api::rotation3d::Rotation3D;
use crate::api::shape::{DeferredShape, Shape, StrokePattern};
use crate::backend::materials::{Material, Shadow};

use super::enums::{
    AlignContent, AlignItems, BoxSizing, Dimension, Display, FlexDirection, ImageFit,
    JustifyContent, Overflow, Position, TextureId,
};
use super::grid::{GridAutoFlow, GridPlacement, GridTrack};
use super::resolved::{Resolved, neutral_radii, neutral_spaces, px_radii, px4, steps4};
use super::style_override::{StyleOverride, lerp_array, lerp_f32};
use crate::api::design::{DesignTokens, Radius, Space};
use crate::api::filter::{BlurRamp, Filter, FilterChain};

mod effects;
mod query;
mod visual;

#[cfg(test)]
pub(crate) use query::lerp_shadows;
pub(crate) use query::{Adjustments, VisualStyleSnapshot};

/// Style properties for a view.
///
/// Uses a builder pattern for ergonomic styling:
/// ```ignore
/// Style::new()
///     .background(Color::WHITE)
///     .corner_radius(Radius::Lg)
///     .padding(Space::Lg)
///     .skew(0.2)
///     .grunge_texture(TextureId(1), 0.3)
/// ```
#[derive(Debug, Clone)]
pub struct Style {
    // === Layout Properties ===
    /// Width of the view.
    pub width: Dimension,
    /// Height of the view.
    pub height: Dimension,
    /// Minimum width.
    pub min_width: Dimension,
    /// Minimum height.
    pub min_height: Dimension,
    /// Maximum width.
    pub max_width: Dimension,
    /// Maximum height.
    pub max_height: Dimension,
    /// How `width` and `height` are measured relative to padding and border
    /// (CSS `box-sizing`). Defaults to [`BoxSizing::BorderBox`].
    pub box_sizing: BoxSizing,
    /// Layout algorithm for children: flexbox (default) or CSS Grid.
    ///
    /// Grid container builders ([`grid_columns`](Self::grid_columns) and
    /// friends) set this to [`Display::Grid`] automatically. As in CSS, flex
    /// properties are inert on a grid container.
    pub display: Display,
    /// Flex direction for children.
    pub flex_direction: FlexDirection,
    /// Main axis alignment.
    pub justify_content: JustifyContent,
    /// Cross axis alignment.
    pub align_items: AlignItems,
    /// How free cross-axis space is shared among lines (grid rows, wrapped
    /// flex lines).
    pub align_content: AlignContent,
    /// This view's own cross-axis alignment in its parent, overriding the
    /// parent's `align_items`; `None` follows it (CSS `align-self: auto`).
    pub align_self: Option<AlignItems>,
    /// Flex grow factor.
    pub flex_grow: f32,
    /// Flex shrink factor.
    pub flex_shrink: f32,
    /// Flex basis — the starting main-axis size before free space is
    /// distributed (CSS `flex-basis`). Axis-agnostic: it acts as width in a
    /// row container and height in a column container. `Auto` (default)
    /// falls back to the item's main-axis size.
    pub flex_basis: Dimension,
    /// Gap between children; [`Space::None`] unless set.
    gap: Resolved<Space>,
    /// Row gap override; `None` falls back to [`gap`](Self::gap).
    row_gap: Option<Resolved<Space>>,
    /// Column gap override; `None` falls back to [`gap`](Self::gap).
    column_gap: Option<Resolved<Space>>,

    // === Grid Properties ===
    /// Explicit column tracks for a grid container (CSS
    /// `grid-template-columns`). Empty (default) means no explicit columns —
    /// auto-placement creates implicit tracks sized by
    /// [`grid_auto_columns`](Self::grid_auto_columns).
    pub grid_template_columns: Vec<GridTrack>,

    /// Explicit row tracks for a grid container (CSS `grid-template-rows`).
    /// Empty (default) means no explicit rows.
    pub grid_template_rows: Vec<GridTrack>,

    /// Sizing for implicit rows created by auto-placement (CSS
    /// `grid-auto-rows`). Empty (default) means `auto`.
    pub grid_auto_rows: Vec<GridTrack>,

    /// Sizing for implicit columns created by auto-placement (CSS
    /// `grid-auto-columns`). Empty (default) means `auto`.
    pub grid_auto_columns: Vec<GridTrack>,

    /// How auto-placed children flow into tracks (CSS `grid-auto-flow`).
    pub grid_auto_flow: GridAutoFlow,

    /// This view's column placement when its **parent** is a grid container
    /// (CSS `grid-column`). Inert under a flex parent, as in CSS.
    pub grid_column: GridPlacement,

    /// This view's row placement when its **parent** is a grid container
    /// (CSS `grid-row`). Inert under a flex parent, as in CSS.
    pub grid_row: GridPlacement,

    /// Margin around the element.
    ///
    /// # Layout Behavior
    ///
    /// Margin values are passed to Taffy for flexbox/grid layout. In flexbox,
    /// margin creates space between this element and its siblings or parent edges.
    ///
    /// # Inspector Visualization
    ///
    /// The visual inspector displays margin as a colored box around the element.
    /// This visualization assumes margin represents actual spacing, not positioning.
    ///
    /// # Recommended Patterns
    ///
    /// - **Centering**: Use `justify_content` and `align_items` on parent
    /// - **Sibling spacing**: Use `gap` on parent
    /// - **Internal spacing**: Use `padding`
    /// - **Specific coordinates**: Use `position: Position::Absolute` with `top`/`left`/etc.
    ///
    /// # Format
    ///
    /// `[top, right, bottom, left]` in pixels.
    margin: [f32; 4],

    // === Position Properties ===
    /// Position mode for this element.
    ///
    /// - `Relative` (default): Element participates in normal layout flow.
    /// - `Absolute`: Element is removed from flow and positioned via inset properties.
    ///
    /// See [`Position`] for details.
    pub position: Position,

    /// Distance from the top edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    /// Supports pixels (`Dimension::Px`) and percentages (`Dimension::Percent`).
    inset_top: Dimension,

    /// Distance from the right edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    /// Supports pixels (`Dimension::Px`) and percentages (`Dimension::Percent`).
    inset_right: Dimension,

    /// Distance from the bottom edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    /// Supports pixels (`Dimension::Px`) and percentages (`Dimension::Percent`).
    inset_bottom: Dimension,

    /// Distance from the left edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    /// Supports pixels (`Dimension::Px`) and percentages (`Dimension::Percent`).
    inset_left: Dimension,

    // === Visual Properties ===
    /// Shape primitive for this element.
    ///
    /// By default, elements are rounded rectangles (`Shape::RoundedRect`).
    /// Use `Shape::Ellipse` for circles/ovals, `Shape::Line` for separators,
    /// or `Shape::Polygon` (via constructors like `Shape::triangle()`) for
    /// custom shapes.
    pub shape: Shape,

    /// Deferred shape that resolves after layout when the view's dimensions are known.
    ///
    /// When set, this takes precedence over [`shape`](Self::shape) during rendering.
    /// The deferred shape is resolved to a concrete [`Shape`] using the view's
    /// final layout dimensions.
    ///
    /// This is useful for shapes like callouts that need pixel-to-normalized
    /// coordinate conversion, which requires knowing the element size.
    pub deferred_shape: Option<DeferredShape>,

    /// Stroke pattern for dashed/dotted lines and borders.
    ///
    /// Applies to `Shape::Line` fill and to borders on any shape.
    pub stroke_pattern: StrokePattern,

    /// Background color
    pub background: Color,
    /// Corner radii [top-left, top-right, bottom-right, bottom-left].
    pub(super) corner_radii: [Resolved<Radius>; 4],
    /// Per-edge border: top edge `(width, color)`.
    border_top: Option<(f32, Color)>,
    /// Per-edge border: right edge `(width, color)`.
    border_right: Option<(f32, Color)>,
    /// Per-edge border: bottom edge `(width, color)`.
    border_bottom: Option<(f32, Color)>,
    /// Per-edge border: left edge `(width, color)`.
    border_left: Option<(f32, Color)>,
    /// Gradient painted into the border annulus (CSS `border-image`).
    ///
    /// Spans the border box in the shape's local space and is clipped to the
    /// border band, compositing over the edge border colours — an opaque
    /// gradient replaces them, a translucent one tints them. Registered with
    /// the `GradientBuffer` at quad conversion, like
    /// [`inline_gradient`](Self::inline_gradient).
    pub border_gradient: Option<Box<crate::backend::gradients::GradientDefinition>>,
    /// CSS `box-shadow` list: stacked outer and inset shadows, in paint order.
    /// Empty = no shadow.
    pub box_shadows: Vec<Shadow>,

    /// CSS `filter`: an ordered, per-element post-process chain — colour grading
    /// now, plus `blur`/`drop-shadow` via the layer-filter pipeline. Empty = none.
    pub filter: FilterChain,

    /// Opacity of everything this view's own box paints (0.0 = invisible,
    /// 1.0 = as painted).
    ///
    /// Applied to the finished pixel, after the fill, image, gradient, border
    /// and shadows composite, so they fade as one surface. Text and
    /// descendants are untouched; [`subtree_opacity`](Self::subtree_opacity)
    /// reaches those. Defaults to `1.0`. Override-layer opacity (from
    /// [`StyleOverride::opacity`]) stacks multiplicatively with this value.
    pub opacity: f32,

    /// Padding inside the element, [top, right, bottom, left].
    padding: [Resolved<Space>; 4],

    /// Controls how content that overflows this View's bounds is handled.
    ///
    /// - `Visible` (default): Children extending beyond bounds are fully rendered
    /// - `Hidden`: Children are clipped to this View's bounds (enables scroll containers)
    pub overflow: Overflow,

    /// When true and `overflow` is `Scroll`, render this container's children to
    /// an offscreen texture and cache that texture across frames.
    ///
    /// This is an opt-in optimization for scroll containers with heavy static
    /// content (long documents, large forms). Leave `false` when the container
    /// simply clips and scrolls interactive UI — every interaction (hover,
    /// press, focus) invalidates the cache, so the offscreen pass becomes pure
    /// overhead.
    ///
    /// Default: `false` (direct rendering every frame).
    pub cache_scroll_content: bool,

    /// When true, this view and its subtree render directly in the main scene
    /// pass (clipped to ancestor scroll viewports) rather than being baked into
    /// an ancestor [`cache_scroll_content`](Self::cache_scroll_content) texture.
    ///
    /// Changes inside an excluded subtree — scroll offsets, `NodeTransform`
    /// fades/offsets, interaction state, or out-of-flow `patch_subtree` updates
    /// — never invalidate ancestor cached scroll containers, and the subtree's
    /// `z_index` orders it directly in the main pass (e.g. above nested cached
    /// scroll blits).
    ///
    /// Default: `false`.
    pub exclude_from_scroll_cache: bool,

    /// Whether to apply backdrop blur effect
    pub backdrop: bool,
    /// Where the backdrop blur ramps from sharp to `backdrop_blur` across the
    /// element; `None` blurs uniformly.
    pub backdrop_ramp: Option<BlurRamp>,
    /// Backdrop blur amount
    pub backdrop_blur: f32,

    // === Transform Properties ===
    /// Z-index for depth ordering. Higher values render on top.
    /// Used by painter's algorithm to sort quads before rendering.
    /// Default is 0.0. Siblings with equal z_index maintain tree order.
    pub z_index: f32,

    /// Horizontal skew/shear factor for slanted geometry.
    /// Positive values slant right, negative slant left.
    pub skew_x: f32,
    /// Rotation angle in radians around the transform origin (2D rotation).
    pub rotation: f32,
    /// Transform origin as normalized coordinates [x, y] where (0,0) is top-left
    /// and (1,1) is bottom-right. Default is [0.5, 0.5] (center).
    /// Transforms (rotation, skew) are applied around this point.
    pub transform_origin: [f32; 2],
    /// Translation offset [x, y] in pixels.
    /// Applied after layout, useful for hover "lift" or press "push" effects.
    pub translation: [f32; 2],

    /// Cascading subtree scale factor.
    ///
    /// When set to a value other than 1.0, all descendant views' positions, sizes,
    /// corner radii, border widths, font sizes, and other dimensional properties
    /// are multiplied by this factor during rendering. Layout (Taffy) is NOT affected —
    /// this is a paint-phase transform only.
    ///
    /// Subtree scales compose multiplicatively through the tree:
    /// parent `subtree_scale(2.0)` + child `subtree_scale(0.5)` = effective 1.0 for grandchildren.
    ///
    /// This is the primitive for zoomable canvases: set `subtree_scale` on the
    /// canvas container and all content scales around the layout origin.
    pub subtree_scale: f32,

    /// Opacity of this view and everything beneath it, composing
    /// multiplicatively through the tree like CSS `opacity`.
    ///
    /// Unlike [`opacity`](Self::opacity), which dims only this view's own
    /// box, this reaches its text and every descendant.
    /// Each primitive is dimmed on its own, so overlapping translucent
    /// descendants blend individually rather than as one flattened surface.
    /// Defaults to `1.0`.
    pub subtree_opacity: f32,

    // === Text Properties ===
    /// Default text color for this view's text content and descendants.
    /// When set, overrides inherited text color during rendering.
    /// Useful for themed roots and hover/pressed states that change text color.
    pub text_color: Option<Color>,
    /// Inheritable font family for this view's text content and descendants.
    ///
    /// Flows down the view tree like [`text_color`](Self::text_color): a child's
    /// `Style::font_family` overrides its parent's, and an explicit
    /// [`View::font_family`](crate::View::font_family) / `TextContent::font_family`
    /// overrides the inherited value.
    pub font_family: Option<std::sync::Arc<str>>,

    // === 3D Transform Properties ===
    /// 3D rotation using axis-angle, euler, or quaternion representation.
    /// When set, overrides the 2D `rotation` field.
    pub rotation_3d: Rotation3D,
    /// 3D scale factors [x, y, z]. Default is [1.0, 1.0, 1.0].
    pub scale_3d: [f32; 3],
    /// Z component of the transform origin, in logical pixels (a length,
    /// like CSS `transform-origin`'s z — never a percentage). Combined
    /// with `transform_origin` [x, y] to form a 3D pivot; a non-zero value
    /// lifts the rotation pivot off the view's plane. Default is 0.0.
    pub transform_origin_z: f32,

    /// Camera distance for perspective-projecting descendants' 3D
    /// rotations, in logical pixels (CSS `perspective: <px>` on a
    /// container).
    ///
    /// `None` (the default) means no camera: descendants' 3D rotations
    /// project orthographically, exactly as before. `Some(d)` establishes
    /// a camera `d` px in front of this view; descendants with
    /// [`rotation_3d`](Self::rotation_3d) foreshorten toward one shared
    /// vanishing point (see [`perspective_origin`](Self::perspective_origin)),
    /// so a column of folding children reads as one coherent 3D space.
    /// Smaller distances exaggerate the effect; 500–1200 px feel like CSS.
    ///
    /// Applies to the whole subtree until a nearer ancestor re-declares
    /// it; the declaring view's own quad is not projected (CSS behavior).
    /// Paint-only: layout, clipping, and hit-testing use the flat rect.
    pub perspective: Option<f32>,

    /// Vanishing point of [`perspective`](Self::perspective), normalized
    /// over this view's rect: (0,0) top-left, (0.5,0.5) center (default),
    /// (1,1) bottom-right (CSS `perspective-origin`). Ignored when
    /// `perspective` is `None`.
    pub perspective_origin: [f32; 2],

    // === Material Reference ===
    /// Material ID for shared effects (border, shadow, gradient, texture, backdrop).
    /// 0 = no material (effects come from Style properties instead).
    /// Non-zero values reference materials in a MaterialCache.
    pub material_id: u32,

    /// Inline material for advanced effects (displacement, specular, inset, etc.).
    ///
    /// When set, this material is auto-registered during quad conversion. This enables
    /// the high-level View/Style API to use optical materials without manual pre-registration.
    ///
    /// Takes precedence over `material_id` and Style effect properties.
    pub inline_material: Option<Box<Material>>,

    // === Gradient Properties ===
    /// Gradient start color. When gradient is enabled, this replaces the solid background.
    pub gradient_start: Color,
    /// Gradient end color.
    pub gradient_end: Color,
    /// Gradient angle in radians. 0 = left-to-right, PI/2 = top-to-bottom.
    pub gradient_angle: f32,
    /// Whether gradient is enabled. When false, uses solid background color.
    pub gradient_enabled: bool,
    /// Whether the simple gradient is conic (angular sweep) rather than linear.
    pub gradient_conic: bool,
    /// Interpolation color space for the simple 2-color gradient.
    ///
    /// The default (`LinearSrgb`) mixes on the GPU's simple gradient path.
    /// Any other space promotes the gradient to a full
    /// [`GradientDefinition`](crate::backend::gradients::GradientDefinition)
    /// at quad conversion, since only the multi-stop sampler interpolates in
    /// Oklab or gamma sRGB. Ignored when `advanced_gradient_id` or
    /// `inline_gradient` is set — those carry their own color space.
    ///
    /// Under gamma compositing
    /// ([`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb)) the default
    /// follows the blend space: browsers interpolate default CSS gradients
    /// on encoded values. An explicit `LinearSrgb` is indistinguishable from
    /// the default — for authored linear-light interpolation under gamma
    /// compositing, use [`inline_gradient`](Self::inline_gradient) with
    /// [`in_srgb_linear`](crate::Gradient::in_srgb_linear), which keeps its
    /// space in every mode.
    pub gradient_color_space: crate::backend::gradients::ColorSpace,
    /// Advanced gradient ID into GradientBuffer.
    ///
    /// When non-zero, overrides the simple 2-color gradient with a multi-stop
    /// gradient from the GradientBuffer. Supports:
    /// - Any number of color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    pub advanced_gradient_id: u32,
    /// Inline gradient definition for auto-registration.
    ///
    /// When set, the gradient is automatically registered with the GradientBuffer
    /// during rendering (in `Quad::to_instance()`). This allows widgets to use
    /// multi-stop gradients without needing direct compositor access.
    ///
    /// Takes precedence over both simple 2-color gradients and `advanced_gradient_id`.
    pub inline_gradient: Option<Box<crate::backend::gradients::GradientDefinition>>,

    // === Material Properties ===
    /// Texture to blend with the background color.
    pub texture: TextureId,
    /// Blend factor between vector color and texture (0.0 = pure color, 1.0 = pure texture).
    pub texture_mix: f32,
    /// Texture tiling scale [x, y]. Default is [1.0, 1.0].
    pub texture_scale: [f32; 2],
    /// Normalized sub-rectangle `[u0, v0, u_span, v_span]` for atlas-packed
    /// textures (such as the SVG icon atlas). Default is `[0.0, 0.0, 1.0, 1.0]`.
    pub(crate) texture_uv_rect: [f32; 4],
    /// Texture array layer index for use with [`TextureArray`].
    ///
    /// When using a texture array (multiple same-sized textures packed into layers),
    /// this specifies which layer to sample. Default is 0.
    ///
    /// This field is ignored when using regular textures (non-array).
    pub texture_layer: u32,
    /// When true, the texture's alpha channel is used as a stencil for the fill color.
    ///
    /// In template mode, `output.rgb = fill_color.rgb` and `output.a = fill_color.a * texture.a`.
    /// This enables icon tinting: rasterize an SVG once in white, then tint to any color at render time.
    pub texture_is_template: bool,
    /// The texture is one of Lumina's own render targets — the image of a
    /// transformed tree — rather than an image. Its texels are premultiplied
    /// in the frame's encoding, which the shader undoes. Only the compositor
    /// binds such a texture, so only it sets this.
    pub(crate) texture_is_render_target: bool,
    /// Controls how an image texture maps to the view's layout box.
    ///
    /// Only relevant when `texture_mix > 0.0` and `image_fit` is not the default.
    /// See [`ImageFit`] for details.
    pub image_fit: ImageFit,

    // === Distortion Properties ===
    /// SDF distortion strength for wobbly/hand-painted edges.
    /// 0.0 = crisp edges, higher values = more organic wobble.
    pub distortion: f32,

    // === Interaction Properties ===
    /// Cursor style when hovering over this view.
    /// The application event loop should call `window.set_cursor()` based on
    /// the hovered view's cursor style.
    pub cursor: CursorStyle,

    /// Whether this view participates in hit testing for pointer events.
    ///
    /// When `false`, pointer events pass through this view to views behind it.
    /// This is useful for visual-only elements that shouldn't block interaction
    /// with underlying content.
    ///
    /// Default is `true` (normal hit testing).
    pub pointer_events: bool,

    /// Whether this view and its entire subtree are inert (non-interactive).
    ///
    /// When `true`, the view and all descendants are skipped during hit testing,
    /// focus traversal, and event dispatch. The subtree is rendered normally but
    /// is entirely non-interactive — no hover, click, scroll, or keyboard focus.
    ///
    /// This differs from [`pointer_events`](Self::pointer_events) which only
    /// affects the view itself while still allowing children to receive events.
    ///
    /// Default is `false`.
    pub inert: bool,

    /// Whether scrolls stay inside this view.
    ///
    /// A scroll that the scrollers under the pointer decline climbs to the
    /// next scroller up the tree — an inner list pinned at its end hands the
    /// gesture to the page. When `true`, that climb ends at this view: nothing
    /// above it receives a scroll that began inside it. The equivalent of CSS
    /// `overscroll-behavior: contain`, for a modal body, a map or a code editor.
    ///
    /// Default is `false` (scrolls chain).
    pub contain_scroll: bool,

    // === Interaction Ripple & Reveal ===
    /// Ripple overlay color. When `Some`, enables Material Design-style ripple
    /// effects on pointer interaction. Typically `text_color.with_alpha(0.12)`.
    pub ripple_color: Option<Color>,
    /// Reveal highlight color. When `Some`, enables Windows Fluent-style
    /// cursor-tracking radial light on hover. Typically `text_color.with_alpha(0.08)`.
    pub reveal_color: Option<Color>,

    // === Outline Properties (Focus Rings) ===
    /// Outline width in pixels (for focus rings).
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    pub outline_width: f32,
    /// Outline color.
    pub outline_color: Color,
    /// Gap between element border and outline.
    pub outline_offset: f32,
    /// Paint only the outline band, nothing of the element itself.
    ///
    /// Set on the clone of an element's quad that carries its outline (see
    /// [`Quad::outline_clone`](crate::Quad::outline_clone)). The clone keeps
    /// the element's shape, transforms and material so the band follows the
    /// element's own SDF; this marker tells the shader to draw the band and
    /// skip fill, border, shadows and effects.
    pub outline_only: bool,

    // === Clip Properties ===
    /// Clip shape for children of this view.
    ///
    /// When set, children are clipped to this shape using stencil-based rendering.
    /// This enables non-rectangular clipping such as circular avatars, polygon masks,
    /// and other shape-based content clipping.
    ///
    /// Unlike `overflow: Overflow::Hidden` which clips to axis-aligned rectangles,
    /// `clip_shape` clips to arbitrary SDF shapes (ellipses, polygons, rounded rects
    /// with per-corner radii, etc.).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Circular clip for an avatar container
    /// Style::new()
    ///     .size(96.0, 96.0)
    ///     .clip_shape(Shape::Ellipse)
    ///
    /// // Rounded rectangle clip
    /// Style::new()
    ///     .size(200.0, 150.0)
    ///     .clip_shape(Shape::RoundedRect)
    ///     .corner_radius(Radius::Xl)
    ///
    /// // Hexagonal clip
    /// Style::new()
    ///     .size(100.0, 100.0)
    ///     .clip_shape(Shape::hexagon())
    /// ```
    pub clip_shape: Option<Shape>,

    /// Alpha mask shape for children of this view.
    ///
    /// When set, children are rendered to an offscreen texture, the mask shape
    /// is rendered to an R8 alpha texture with smooth SDF falloff, and the two
    /// are composited together. This enables gradient/feathered clipping where
    /// content fades at the mask boundary instead of being sharply cut.
    ///
    /// For hard-edge clipping, prefer [`clip_shape`](Self::clip_shape) which
    /// uses the stencil buffer (cheaper — no offscreen texture needed).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Soft circular mask with 8px feathered edge
    /// Style::new()
    ///     .size(200.0, 200.0)
    ///     .alpha_mask(Shape::Ellipse)
    ///     .alpha_mask_feather(8.0)
    ///
    /// // Hexagonal mask with default anti-aliased edge
    /// Style::new()
    ///     .size(150.0, 150.0)
    ///     .alpha_mask(Shape::hexagon())
    /// ```
    pub alpha_mask: Option<Shape>,

    /// Feather width for alpha mask edge softness in logical pixels.
    ///
    /// Controls how many pixels the mask transitions from fully opaque (inside)
    /// to fully transparent (outside). Defaults to 1.0 (anti-aliased edge).
    /// Higher values create a softer, more gradual fade.
    pub alpha_mask_feather: f32,

    // === HDR Properties ===
    /// Whether this view contains HDR content.
    ///
    /// Semantic marker for views displaying HDR images, emissive effects, or
    /// super-white UI accents. When the `hdr` feature is enabled, values > 1.0
    /// flow through the Rgba16Float compositor intermediate and are tone-mapped
    /// at the final output stage rather than being clamped.
    pub hdr_content: bool,

    /// Per-view exposure adjustment in EV stops.
    ///
    /// Applied as `color.rgb *= pow(2.0, exposure)` in the fragment shader
    /// before compositing into the intermediate buffer. 0.0 = no change.
    ///
    /// This is a creative offset — the global `HdrConfig::exposure_ev` on the
    /// Renderer sets the baseline, and this shifts relative to it.
    pub exposure: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self::new()
    }
}

impl Style {
    /// Creates a new empty style.
    #[inline]
    pub const fn new() -> Self {
        Self {
            // Layout defaults
            width: Dimension::Auto,
            height: Dimension::Auto,
            min_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_width: Dimension::Auto,
            max_height: Dimension::Auto,
            box_sizing: BoxSizing::BorderBox,
            display: Display::Flex,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::Start,
            align_items: AlignItems::Stretch,
            align_content: AlignContent::Stretch,
            align_self: None,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Dimension::Auto,
            gap: Resolved::<Space>::neutral(Space::None),
            row_gap: None,
            column_gap: None,
            grid_template_columns: Vec::new(),
            grid_template_rows: Vec::new(),
            grid_auto_rows: Vec::new(),
            grid_auto_columns: Vec::new(),
            grid_auto_flow: GridAutoFlow::Row,
            grid_column: GridPlacement::Auto,
            grid_row: GridPlacement::Auto,
            margin: [0.0; 4],
            // Position defaults
            position: Position::Relative,
            inset_top: Dimension::Auto,
            inset_right: Dimension::Auto,
            inset_bottom: Dimension::Auto,
            inset_left: Dimension::Auto,
            // Visual defaults
            shape: Shape::RoundedRect,
            deferred_shape: None,
            stroke_pattern: StrokePattern::SOLID,
            background: Color::TRANSPARENT,
            corner_radii: neutral_radii([Radius::None; 4]),
            border_top: None,
            border_right: None,
            border_bottom: None,
            border_left: None,
            border_gradient: None,
            box_shadows: Vec::new(),
            filter: FilterChain::empty(),
            opacity: 1.0,
            padding: neutral_spaces([Space::None; 4]),
            overflow: Overflow::Visible,
            cache_scroll_content: false,
            exclude_from_scroll_cache: false,
            backdrop: false,
            backdrop_ramp: None,
            backdrop_blur: 0.0,
            // Transform defaults
            z_index: 0.0,
            skew_x: 0.0,
            rotation: 0.0,
            transform_origin: [0.5, 0.5], // Center by default
            translation: [0.0, 0.0],
            subtree_scale: 1.0,
            subtree_opacity: 1.0,
            // Text defaults
            text_color: None,
            font_family: None,
            // 3D transform defaults
            rotation_3d: Rotation3D::None,
            scale_3d: [1.0, 1.0, 1.0],
            transform_origin_z: 0.0,
            perspective: None,
            perspective_origin: [0.5, 0.5],
            // Material defaults
            material_id: 0,
            inline_material: None,
            // Gradient defaults
            gradient_start: Color::TRANSPARENT,
            gradient_end: Color::TRANSPARENT,
            gradient_angle: 0.0,
            gradient_enabled: false,
            gradient_conic: false,
            gradient_color_space: crate::backend::gradients::ColorSpace::LinearSrgb,
            advanced_gradient_id: 0,
            inline_gradient: None,
            // Texture defaults
            texture: TextureId::NONE,
            texture_mix: 0.0,
            texture_scale: [1.0, 1.0],
            texture_uv_rect: [0.0, 0.0, 1.0, 1.0],
            texture_layer: 0,
            texture_is_template: false,
            texture_is_render_target: false,
            image_fit: ImageFit::Cover,
            // Distortion default
            distortion: 0.0,
            // Interaction defaults
            cursor: CursorStyle::Default,
            pointer_events: true,
            inert: false,
            contain_scroll: false,
            // Ripple/reveal defaults
            ripple_color: None,
            reveal_color: None,
            // Outline defaults
            outline_width: 0.0,
            outline_color: Color::TRANSPARENT,
            outline_offset: 0.0,
            outline_only: false,
            // Clip defaults
            clip_shape: None,
            // Alpha mask defaults
            alpha_mask: None,
            alpha_mask_feather: 1.0,
            // HDR defaults
            hdr_content: false,
            exposure: 0.0,
        }
    }

    // === Layout Builders ===

    /// Sets fixed width in pixels.
    #[inline]
    pub const fn width(mut self, px: f32) -> Self {
        self.width = Dimension::Px(px);
        self
    }

    /// Sets fixed height in pixels.
    #[inline]
    pub const fn height(mut self, px: f32) -> Self {
        self.height = Dimension::Px(px);
        self
    }

    /// Sets both width and height in pixels.
    #[inline]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Dimension::Px(width);
        self.height = Dimension::Px(height);
        self
    }

    /// Sets width as percentage of parent.
    ///
    /// # Arguments
    ///
    /// * `percent` - The actual percentage value where 100.0 = 100%, 50.0 = 50%, etc.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent width
    /// Style::new().width_percent(50.0)  // 50%
    ///
    /// // Fill full parent width
    /// Style::new().width_percent(100.0)  // 100%
    /// ```
    ///
    /// # See Also
    ///
    /// - [`width_fraction`](Self::width_fraction) - Uses 0.0-1.0 convention (1.0 = 100%)
    #[inline]
    pub const fn width_percent(mut self, percent: f32) -> Self {
        self.width = Dimension::Percent(percent);
        self
    }

    /// Sets height as percentage of parent.
    ///
    /// # Arguments
    ///
    /// * `percent` - The actual percentage value where 100.0 = 100%, 50.0 = 50%, etc.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent height
    /// Style::new().height_percent(50.0)  // 50%
    ///
    /// // Fill full parent height
    /// Style::new().height_percent(100.0)  // 100%
    /// ```
    ///
    /// # See Also
    ///
    /// - [`height_fraction`](Self::height_fraction) - Uses 0.0-1.0 convention (1.0 = 100%)
    #[inline]
    pub const fn height_percent(mut self, percent: f32) -> Self {
        self.height = Dimension::Percent(percent);
        self
    }

    /// Sets how `width` and `height` are measured relative to padding and
    /// borders (CSS `box-sizing`). Defaults to [`BoxSizing::BorderBox`].
    #[inline]
    pub const fn box_sizing(mut self, box_sizing: BoxSizing) -> Self {
        self.box_sizing = box_sizing;
        self
    }

    /// Sets width as a fraction of parent (0.0 to 1.0).
    ///
    /// This uses the intuitive 0.0-1.0 convention where 1.0 = 100%.
    ///
    /// # Arguments
    ///
    /// * `fraction` - A value from 0.0 to 1.0 where 1.0 = 100% of parent width
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent width
    /// Style::new().width_fraction(0.5)  // 50%
    ///
    /// // Fill full parent width
    /// Style::new().width_fraction(1.0)  // 100%
    /// ```
    ///
    /// # Panics (debug builds only)
    ///
    /// Panics if `fraction` is negative or greater than 2.0 (allowing some overshoot
    /// for animation purposes, but catching likely mistakes like passing 100.0).
    #[inline]
    pub fn width_fraction(mut self, fraction: f32) -> Self {
        debug_assert!(
            (0.0..=2.0).contains(&fraction),
            "width_fraction expects 0.0-1.0 (where 1.0 = 100%), got {}. \
             Did you mean width_percent({})?",
            fraction,
            fraction
        );
        self.width = Dimension::Percent(fraction * 100.0);
        self
    }

    /// Sets height as a fraction of parent (0.0 to 1.0).
    ///
    /// This uses the intuitive 0.0-1.0 convention where 1.0 = 100%.
    ///
    /// # Arguments
    ///
    /// * `fraction` - A value from 0.0 to 1.0 where 1.0 = 100% of parent height
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent height
    /// Style::new().height_fraction(0.5)  // 50%
    ///
    /// // Fill full parent height
    /// Style::new().height_fraction(1.0)  // 100%
    /// ```
    ///
    /// # Panics (debug builds only)
    ///
    /// Panics if `fraction` is negative or greater than 2.0 (allowing some overshoot
    /// for animation purposes, but catching likely mistakes like passing 100.0).
    #[inline]
    pub fn height_fraction(mut self, fraction: f32) -> Self {
        debug_assert!(
            (0.0..=2.0).contains(&fraction),
            "height_fraction expects 0.0-1.0 (where 1.0 = 100%), got {}. \
             Did you mean height_percent({})?",
            fraction,
            fraction
        );
        self.height = Dimension::Percent(fraction * 100.0);
        self
    }

    /// Sets both width and height as fractions of parent (0.0 to 1.0).
    ///
    /// Convenience method combining [`width_fraction`](Self::width_fraction) and
    /// [`height_fraction`](Self::height_fraction).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill entire parent
    /// Style::new().size_fraction(1.0, 1.0)  // 100% x 100%
    ///
    /// // Half width, full height
    /// Style::new().size_fraction(0.5, 1.0)  // 50% x 100%
    /// ```
    #[inline]
    pub fn size_fraction(self, width: f32, height: f32) -> Self {
        self.width_fraction(width).height_fraction(height)
    }

    /// Sets both width and height to 100% of available space.
    ///
    /// This works for both root views (fills the viewport) and child views
    /// (fills the parent container).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Root view that fills the window
    /// let root = View::new().style(Style::new().fill().background(Color::WHITE));
    ///
    /// // Child that fills its parent
    /// let child = View::new().style(Style::new().fill().background(Color::BLUE));
    /// ```
    ///
    /// # Equivalent To
    ///
    /// ```ignore
    /// Style::new().width_percent(100.0).height_percent(100.0)
    /// // or
    /// Style::new().size_fraction(1.0, 1.0)
    /// ```
    #[inline]
    pub const fn fill(mut self) -> Self {
        self.width = Dimension::Percent(100.0);
        self.height = Dimension::Percent(100.0);
        self
    }

    /// Sets width to fill available space (flex_grow = 1).
    #[inline]
    pub const fn width_fill(mut self) -> Self {
        self.flex_grow = 1.0;
        self
    }

    /// Sets minimum width in pixels.
    #[inline]
    pub const fn min_width(mut self, px: f32) -> Self {
        self.min_width = Dimension::Px(px);
        self
    }

    /// Sets minimum height in pixels.
    #[inline]
    pub const fn min_height(mut self, px: f32) -> Self {
        self.min_height = Dimension::Px(px);
        self
    }

    /// Sets maximum width in pixels.
    #[inline]
    pub const fn max_width(mut self, px: f32) -> Self {
        self.max_width = Dimension::Px(px);
        self
    }

    /// Sets maximum height in pixels.
    #[inline]
    pub const fn max_height(mut self, px: f32) -> Self {
        self.max_height = Dimension::Px(px);
        self
    }

    /// Sets flex direction for children layout.
    #[inline]
    pub const fn flex_direction(mut self, direction: FlexDirection) -> Self {
        self.flex_direction = direction;
        self
    }

    /// Sets layout direction to row (horizontal).
    #[inline]
    pub const fn row(mut self) -> Self {
        self.flex_direction = FlexDirection::Row;
        self
    }

    /// Sets layout direction to column (vertical).
    #[inline]
    pub const fn column(mut self) -> Self {
        self.flex_direction = FlexDirection::Column;
        self
    }

    /// Sets main axis alignment (justify-content).
    #[inline]
    pub const fn justify(mut self, justify: JustifyContent) -> Self {
        self.justify_content = justify;
        self
    }

    /// Sets cross axis alignment (align-items).
    #[inline]
    pub const fn align(mut self, align: AlignItems) -> Self {
        self.align_items = align;
        self
    }

    /// Sets how free cross-axis space is shared among lines (align-content).
    /// [`AlignContent::Start`] keeps a grid's rows at their own height when
    /// the grid is taller than its content.
    #[inline]
    pub const fn align_content(mut self, align: AlignContent) -> Self {
        self.align_content = align;
        self
    }

    /// Sets this view's own cross-axis alignment in its parent
    /// (align-self), whatever the parent's `align_items`:
    /// [`AlignItems::Stretch`] fills a row's height or a column's width.
    #[inline]
    pub const fn align_self(mut self, align: AlignItems) -> Self {
        self.align_self = Some(align);
        self
    }

    /// Centers children (and direct text on leaf views) on both axes.
    #[inline]
    pub const fn center(mut self) -> Self {
        self.justify_content = JustifyContent::Center;
        self.align_items = AlignItems::Center;
        self
    }

    /// Sets flex grow factor.
    #[inline]
    pub const fn flex_grow(mut self, grow: f32) -> Self {
        self.flex_grow = grow;
        self
    }

    /// Sets flex shrink factor.
    #[inline]
    pub const fn flex_shrink(mut self, shrink: f32) -> Self {
        self.flex_shrink = shrink;
        self
    }

    /// Sets the flex basis in pixels (CSS `flex-basis`).
    ///
    /// The basis is the starting main-axis size before free space is
    /// distributed: width in a row container, height in a column container.
    #[inline]
    pub const fn flex_basis(mut self, px: f32) -> Self {
        self.flex_basis = Dimension::Px(px);
        self
    }

    /// Sets the flex basis as a percentage (0–100) of the parent's main-axis size.
    #[inline]
    pub const fn flex_basis_percent(mut self, percent: f32) -> Self {
        self.flex_basis = Dimension::Percent(percent);
        self
    }

    /// Makes this view flexible with the given grow factor — the CSS `flex: n`
    /// shorthand: grow `factor`, shrink `1`, basis `0`.
    ///
    /// The zero basis is the point: siblings share space in exact proportion
    /// to their factors, ignoring content size. It also lets space freed by a
    /// `max_width`-capped sibling be reabsorbed — with the default auto basis,
    /// that space is simply left dead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Sidebar takes 1 share, content takes 3 — a 25% / 75% split that
    /// // holds at any window width.
    /// let sidebar = View::new().style(Style::new().flex(1.0));
    /// let content = View::new().style(Style::new().flex(3.0));
    /// let split = View::new().style(Style::new().row()).children(vec![sidebar, content]);
    /// ```
    #[inline]
    pub const fn flex(mut self, factor: f32) -> Self {
        self.flex_grow = factor;
        self.flex_shrink = 1.0;
        self.flex_basis = Dimension::Px(0.0);
        self
    }

    /// Sets the gap between children.
    ///
    /// Unset, the gap is [`Space::None`] (0 px, matching CSS flex/grid) so raw
    /// structural containers stay flush; high-level stack layouts supply their
    /// own scale default.
    #[inline]
    pub const fn gap(mut self, gap: Space) -> Self {
        self.gap = Resolved::<Space>::neutral(gap);
        self
    }

    /// Sets the row gap, overriding [`gap`](Self::gap) on that axis.
    ///
    /// Applies between flex lines and grid rows.
    #[inline]
    pub const fn row_gap(mut self, gap: Space) -> Self {
        self.row_gap = Some(Resolved::<Space>::neutral(gap));
        self
    }

    /// Sets the column gap, overriding [`gap`](Self::gap) on that axis.
    ///
    /// Applies between flex items and grid columns.
    #[inline]
    pub const fn column_gap(mut self, gap: Space) -> Self {
        self.column_gap = Some(Resolved::<Space>::neutral(gap));
        self
    }

    // === Grid Builders ===

    /// Makes this view a grid container (CSS `display: grid`).
    ///
    /// Only needed for grids with purely implicit tracks — the track-list
    /// builders ([`grid_columns`](Self::grid_columns),
    /// [`grid_rows`](Self::grid_rows), [`grid_auto_rows`](Self::grid_auto_rows),
    /// [`grid_auto_columns`](Self::grid_auto_columns),
    /// [`grid_auto_flow`](Self::grid_auto_flow)) switch to grid automatically.
    #[inline]
    pub const fn grid(mut self) -> Self {
        self.display = Display::Grid;
        self
    }

    /// Sets explicit column tracks and makes this view a grid container.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fixed sidebar + fluid main column:
    /// Style::new().grid_columns([GridTrack::Px(240.0), GridTrack::Fr(1.0)])
    ///
    /// // Responsive card grid — as many ≥280px equal columns as fit:
    /// Style::new().grid_columns([GridTrack::repeat(
    ///     RepeatCount::AutoFill,
    ///     vec![GridTrack::minmax(TrackBound::Px(280.0), TrackBound::Fr(1.0))],
    /// )])
    /// ```
    #[inline]
    pub fn grid_columns(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_template_columns = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets explicit row tracks and makes this view a grid container.
    #[inline]
    pub fn grid_rows(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_template_rows = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets the sizing of implicit rows created by auto-placement and makes
    /// this view a grid container.
    #[inline]
    pub fn grid_auto_rows(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_auto_rows = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets the sizing of implicit columns created by auto-placement and
    /// makes this view a grid container.
    #[inline]
    pub fn grid_auto_columns(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_auto_columns = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets how auto-placed children flow into tracks and makes this view a
    /// grid container.
    #[inline]
    pub const fn grid_auto_flow(mut self, flow: GridAutoFlow) -> Self {
        self.grid_auto_flow = flow;
        self.display = Display::Grid;
        self
    }

    /// Sets this view's column placement within its grid **parent**.
    ///
    /// Does not make this view a grid container — the parent decides the
    /// layout algorithm, as in CSS.
    #[inline]
    pub const fn grid_column(mut self, placement: GridPlacement) -> Self {
        self.grid_column = placement;
        self
    }

    /// Sets this view's row placement within its grid **parent**.
    #[inline]
    pub const fn grid_row(mut self, placement: GridPlacement) -> Self {
        self.grid_row = placement;
        self
    }

    /// Makes this view span the given number of columns in its grid parent.
    #[inline]
    pub const fn grid_column_span(mut self, span: u16) -> Self {
        self.grid_column = GridPlacement::Span(span);
        self
    }

    /// Makes this view span the given number of rows in its grid parent.
    #[inline]
    pub const fn grid_row_span(mut self, span: u16) -> Self {
        self.grid_row = GridPlacement::Span(span);
        self
    }

    /// Sets uniform margin on all sides.
    #[inline]
    pub const fn margin(mut self, m: f32) -> Self {
        self.margin = [m; 4];
        self
    }

    /// Sets individual margin values [top, right, bottom, left].
    #[inline]
    pub const fn margin_edges(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.margin = [top, right, bottom, left];
        self
    }

    /// Sets margin using vertical and horizontal values.
    ///
    /// This is a shorthand similar to CSS's two-value margin syntax:
    /// `margin_vh(8.0, 16.0)` is equivalent to `margin_edges(8.0, 16.0, 8.0, 16.0)`.
    ///
    /// # Arguments
    ///
    /// * `vertical` - Top and bottom margin in pixels
    /// * `horizontal` - Left and right margin in pixels
    #[inline]
    pub const fn margin_vh(mut self, vertical: f32, horizontal: f32) -> Self {
        self.margin = [vertical, horizontal, vertical, horizontal];
        self
    }

    /// Sets the top margin.
    #[inline]
    pub const fn margin_top(mut self, m: f32) -> Self {
        self.margin[0] = m;
        self
    }

    /// Sets the right margin.
    #[inline]
    pub const fn margin_right(mut self, m: f32) -> Self {
        self.margin[1] = m;
        self
    }

    /// Sets the bottom margin.
    #[inline]
    pub const fn margin_bottom(mut self, m: f32) -> Self {
        self.margin[2] = m;
        self
    }

    /// Sets the left margin.
    #[inline]
    pub const fn margin_left(mut self, m: f32) -> Self {
        self.margin[3] = m;
        self
    }

    // === Position Builders ===

    /// Sets the position mode.
    #[inline]
    pub const fn position(mut self, position: Position) -> Self {
        self.position = position;
        self
    }

    /// Sets the element to absolute positioning.
    ///
    /// Absolute elements are removed from normal layout flow and positioned
    /// relative to their nearest positioned ancestor. Use `top()`, `right()`,
    /// `bottom()`, `left()` to specify the position.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Position a badge in the top-right corner
    /// Style::new()
    ///     .absolute()
    ///     .top(8.0)
    ///     .right(8.0)
    ///     .size(24.0, 24.0)
    /// ```
    #[inline]
    pub const fn absolute(mut self) -> Self {
        self.position = Position::Absolute;
        self
    }

    /// Sets the distance from the top edge in pixels (for absolute positioning).
    #[inline]
    pub const fn top(mut self, px: f32) -> Self {
        self.inset_top = Dimension::Px(px);
        self
    }

    /// Sets the distance from the top edge as a percentage of the parent's height.
    #[inline]
    pub const fn top_percent(mut self, percent: f32) -> Self {
        self.inset_top = Dimension::Percent(percent);
        self
    }

    /// Sets the distance from the right edge in pixels (for absolute positioning).
    #[inline]
    pub const fn right(mut self, px: f32) -> Self {
        self.inset_right = Dimension::Px(px);
        self
    }

    /// Sets the distance from the right edge as a percentage of the parent's width.
    #[inline]
    pub const fn right_percent(mut self, percent: f32) -> Self {
        self.inset_right = Dimension::Percent(percent);
        self
    }

    /// Sets the distance from the bottom edge in pixels (for absolute positioning).
    #[inline]
    pub const fn bottom(mut self, px: f32) -> Self {
        self.inset_bottom = Dimension::Px(px);
        self
    }

    /// Sets the distance from the bottom edge as a percentage of the parent's height.
    #[inline]
    pub const fn bottom_percent(mut self, percent: f32) -> Self {
        self.inset_bottom = Dimension::Percent(percent);
        self
    }

    /// Sets the distance from the left edge in pixels (for absolute positioning).
    #[inline]
    pub const fn left(mut self, px: f32) -> Self {
        self.inset_left = Dimension::Px(px);
        self
    }

    /// Sets the distance from the left edge as a percentage of the parent's width.
    #[inline]
    pub const fn left_percent(mut self, percent: f32) -> Self {
        self.inset_left = Dimension::Percent(percent);
        self
    }

    /// Sets all inset values at once in pixels (for absolute positioning).
    ///
    /// # Arguments
    ///
    /// * `top` - Distance from top edge
    /// * `right` - Distance from right edge
    /// * `bottom` - Distance from bottom edge
    /// * `left` - Distance from left edge
    #[inline]
    pub const fn inset(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.inset_top = Dimension::Px(top);
        self.inset_right = Dimension::Px(right);
        self.inset_bottom = Dimension::Px(bottom);
        self.inset_left = Dimension::Px(left);
        self
    }
}

#[cfg(test)]
#[path = "../style_tests.rs"]
mod style_tests;

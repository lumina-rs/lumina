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
    /// Gap between children; [`Space::Md`] unless set.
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
    /// Default text color for this view's text content.
    /// When set, overrides TextContent.color during rendering.
    /// Useful for hover/pressed states that change text color.
    pub text_color: Option<Color>,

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
            gap: Resolved::<Space>::neutral(Space::Md),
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
            padding: neutral_spaces([Space::Px(0.0); 4]),
            overflow: Overflow::Visible,
            cache_scroll_content: false,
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

    /// Centers children on both axes.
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
    /// Unset, the gap is [`Space::Md`]: siblings in a group are separated by
    /// the scale's middle step, and children meant to touch say
    /// `Space::Px(0.0)`.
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

    // === Visual Builders ===

    /// Sets the shape primitive for this element.
    ///
    /// By default, elements are rounded rectangles. Use this to render
    /// triangles, ellipses, polygons, callouts, or stars instead.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape, TriangleDirection};
    ///
    /// // Dropdown indicator triangle
    /// Style::new()
    ///     .shape(Shape::triangle(TriangleDirection::Down))
    ///     .size(12.0, 8.0)
    ///     .background(Color::GRAY);
    ///
    /// // Circular avatar
    /// Style::new()
    ///     .shape(Shape::Ellipse)
    ///     .size(48.0, 48.0)
    ///     .background(Color::BLUE);
    ///
    /// // Hexagonal button
    /// Style::new()
    ///     .shape(Shape::hexagon())
    ///     .size(80.0, 80.0);
    /// ```
    #[inline]
    pub fn shape(mut self, shape: Shape) -> Self {
        self.shape = shape;
        self
    }

    /// Sets shape to an ellipse/circle.
    ///
    /// Convenience method equivalent to `.shape(Shape::Ellipse)`.
    /// A square element produces a perfect circle.
    #[inline]
    pub fn ellipse(mut self) -> Self {
        self.shape = Shape::Ellipse;
        self
    }

    /// Sets a deferred callout shape that resolves after layout.
    ///
    /// The callout's polygon vertices are computed from the view's resolved
    /// pixel dimensions, so there's no need to know the size up front.
    /// This is the preferred way to create callout shapes for auto-sized views.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, CalloutConfig, Edge, Color};
    ///
    /// // Tooltip with bottom pointer — no hardcoded dimensions needed
    /// Style::new()
    ///     .callout(CalloutConfig::new(Edge::Bottom).corner_radius(6.0))
    ///     .background(Color::WHITE)
    ///     .padding(Space::Lg)
    /// ```
    #[inline]
    pub fn callout(mut self, config: crate::api::shape::CalloutConfig) -> Self {
        self.deferred_shape = Some(DeferredShape::Callout(config));
        self
    }

    /// Sets the stroke pattern for dashed/dotted lines and borders.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape, StrokePattern, Color};
    ///
    /// // Dashed separator line
    /// Style::new()
    ///     .shape(Shape::line_horizontal())
    ///     .size(200.0, 1.0)
    ///     .stroke_pattern(StrokePattern::dashed(8.0, 4.0))
    ///     .background(Color::GRAY);
    ///
    /// // Dotted focus indicator
    /// Style::new()
    ///     .border(1.0, Color::BLUE)
    ///     .stroke_pattern(StrokePattern::dotted(2.0));
    ///
    /// // Animated "marching ants" selection
    /// Style::new()
    ///     .border(1.0, Color::BLACK)
    ///     .stroke_pattern(StrokePattern::dashed(4.0, 4.0).with_offset(time * 30.0));
    /// ```
    #[inline]
    pub const fn stroke_pattern(mut self, pattern: StrokePattern) -> Self {
        self.stroke_pattern = pattern;
        self
    }

    /// Sets the background color.
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = color;
        self
    }

    /// Sets one corner radius for all four corners.
    #[inline]
    pub const fn corner_radius(mut self, radius: Radius) -> Self {
        self.corner_radii = neutral_radii([radius; 4]);
        self
    }

    /// Sets each corner's radius: [top-left, top-right, bottom-right,
    /// bottom-left].
    #[inline]
    pub const fn corner_radii(mut self, radii: [Radius; 4]) -> Self {
        self.corner_radii = neutral_radii(radii);
        self
    }

    /// Sets a uniform border on all four edges.
    #[inline]
    pub const fn border(mut self, width: f32, color: Color) -> Self {
        let edge = Some((width, color));
        self.border_top = edge;
        self.border_right = edge;
        self.border_bottom = edge;
        self.border_left = edge;
        self
    }

    /// Sets a uniform border painted from a gradient (CSS `border-image`).
    ///
    /// The gradient spans the border box and is clipped to the border band. A
    /// conic gradient therefore sweeps around the outline, which is the usual
    /// intent for a rainbow or animated border:
    ///
    /// ```
    /// use lumina::api::{Color, Style};
    /// use lumina::{Gradient, Radius};
    ///
    /// Style::new()
    ///     .corner_radius(Radius::Xl)
    ///     .border_gradient(3.0, Gradient::conic()
    ///         .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
    ///         .stop(Color::srgb(0.0, 1.0, 0.0), 0.33)
    ///         .stop(Color::srgb(0.0, 0.0, 1.0), 0.66)
    ///         .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
    ///         .build());
    /// ```
    ///
    /// The border colour is left transparent so the gradient shows on its own.
    /// To tint a solid border with a translucent gradient, call
    /// [`border`](Self::border) afterwards — the gradient composites over
    /// whatever colour the edges carry.
    #[inline]
    pub fn border_gradient(
        mut self,
        width: f32,
        gradient: crate::backend::gradients::GradientDefinition,
    ) -> Self {
        self = self.border(width, Color::TRANSPARENT);
        self.border_gradient = Some(Box::new(gradient));
        self
    }

    /// Sets a border on only the top edge.
    #[inline]
    pub const fn border_top(mut self, width: f32, color: Color) -> Self {
        self.border_top = Some((width, color));
        self
    }

    /// Sets a border on only the right edge.
    #[inline]
    pub const fn border_right(mut self, width: f32, color: Color) -> Self {
        self.border_right = Some((width, color));
        self
    }

    /// Sets a border on only the bottom edge.
    #[inline]
    pub const fn border_bottom(mut self, width: f32, color: Color) -> Self {
        self.border_bottom = Some((width, color));
        self
    }

    /// Sets a border on only the left edge.
    #[inline]
    pub const fn border_left(mut self, width: f32, color: Color) -> Self {
        self.border_left = Some((width, color));
        self
    }

    /// Per-edge borders `[top, right, bottom, left]`, each `Some((width, color))`
    /// when declared.
    #[inline]
    pub const fn border_edges(&self) -> [Option<(f32, Color)>; 4] {
        [
            self.border_top,
            self.border_right,
            self.border_bottom,
            self.border_left,
        ]
    }

    /// Overwrites all four border edges `[top, right, bottom, left]`.
    #[inline]
    pub(crate) const fn set_border_edges(&mut self, edges: [Option<(f32, Color)>; 4]) {
        self.border_top = edges[0];
        self.border_right = edges[1];
        self.border_bottom = edges[2];
        self.border_left = edges[3];
    }

    /// Returns the layout border widths `[top, right, bottom, left]` in logical
    /// pixels (clamped non-negative).
    ///
    /// Follows the same precedence as quad lowering: if an
    /// [`inline_material`](Self::inline_material) is attached, its border
    /// widths govern both layout and paint; otherwise the per-edge style
    /// fields do. A border with a transparent colour (such as
    /// `border_gradient` or a placeholder `border(1.0, Color::TRANSPARENT)`)
    /// still reserves its width in layout, matching CSS.
    #[inline]
    pub fn border_widths(&self) -> [f32; 4] {
        if let Some(ref mat) = self.inline_material {
            return mat.border_widths();
        }
        [
            self.border_top.map_or(0.0, |(w, _)| w.max(0.0)),
            self.border_right.map_or(0.0, |(w, _)| w.max(0.0)),
            self.border_bottom.map_or(0.0, |(w, _)| w.max(0.0)),
            self.border_left.map_or(0.0, |(w, _)| w.max(0.0)),
        ]
    }

    /// Multiplies every declared border width by `factor`, matching a
    /// paint-time scale transform (`subtree_scale` / `RenderTransform`).
    #[inline]
    pub(crate) fn scale_borders(&mut self, factor: f32) {
        if (factor - 1.0).abs() < 1e-6 {
            return;
        }
        for (w, _) in [
            &mut self.border_top,
            &mut self.border_right,
            &mut self.border_bottom,
            &mut self.border_left,
        ]
        .into_iter()
        .flatten()
        {
            *w *= factor;
        }
        if let Some(ref mut mat) = self.inline_material {
            mat.scale_borders(factor);
        }
    }

    /// Returns true if any edge has a visible border.
    #[inline]
    pub fn has_visible_border(&self) -> bool {
        Self::edge_visible(self.border_top)
            || Self::edge_visible(self.border_right)
            || Self::edge_visible(self.border_bottom)
            || Self::edge_visible(self.border_left)
    }

    /// Whether an image texture is mixed into the fill.
    #[inline]
    pub fn shows_texture(&self) -> bool {
        self.texture_mix > 0.0 && self.texture.0 > 0
    }

    /// Whether this style draws anything of its own: a fill (background,
    /// gradient, material, or image texture), a border, or a backdrop filter
    /// (which paints the blurred scene behind the element, as CSS
    /// `backdrop-filter` does on a transparent box). A view whose style
    /// paints nothing emits no quad, whatever its size.
    #[inline]
    pub fn paints(&self) -> bool {
        self.background.a > 0.0
            || self.backdrop
            || self.has_visible_border()
            || self.material_id > 0
            || self.inline_material.is_some()
            || self.gradient_enabled
            // A gradient border leaves the edge colours transparent, so
            // `has_visible_border` cannot see it.
            || self.border_gradient.is_some()
            || self.shows_texture()
    }

    /// Returns the uniform border `(width, color)` if all four edges are
    /// identical.
    #[inline]
    pub fn uniform_border(&self) -> Option<(f32, Color)> {
        let t = self.border_top?;
        if self.border_right == Some(t)
            && self.border_bottom == Some(t)
            && self.border_left == Some(t)
        {
            Some(t)
        } else {
            None
        }
    }

    #[inline]
    fn edge_visible(edge: Option<(f32, Color)>) -> bool {
        matches!(edge, Some((w, c)) if w > 0.0 && c.a > 0.0)
    }

    /// Sets a single drop shadow, replacing any existing shadow list.
    ///
    /// Sugar for a one-element [`box_shadow`](Self::box_shadow): outer, no
    /// spread. `softness` is the CSS blur radius.
    #[inline]
    pub fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.box_shadows = vec![Shadow {
            offset,
            blur: softness,
            spread: 0.0,
            color,
            inset: false,
        }];
        self
    }

    /// Sets the CSS `box-shadow` list: any number of stacked outer and inset
    /// shadows, composited in order. Replaces any existing shadows.
    #[inline]
    pub fn box_shadow(mut self, shadows: impl Into<Vec<Shadow>>) -> Self {
        self.box_shadows = shadows.into();
        self
    }

    /// Sets the CSS `filter` chain (per-element post-processing). Replaces any
    /// existing filter. Accepts a single [`Filter`], a [`FilterChain`], or a
    /// `Vec<Filter>`.
    #[inline]
    pub fn filter(mut self, chain: impl Into<FilterChain>) -> Self {
        self.filter = chain.into();
        self
    }

    /// Sets the same padding on all sides.
    ///
    /// Padding has no default: an inset compounds at every level of nesting,
    /// so each container states its own.
    #[inline]
    pub const fn padding(mut self, p: Space) -> Self {
        self.padding = neutral_spaces([p; 4]);
        self
    }

    /// Sets each side's padding.
    #[inline]
    pub const fn padding_edges(
        mut self,
        top: Space,
        right: Space,
        bottom: Space,
        left: Space,
    ) -> Self {
        self.padding = neutral_spaces([top, right, bottom, left]);
        self
    }

    /// Sets padding using vertical and horizontal values, like CSS's
    /// two-value `padding`: `padding_vh(Space::Sm, Space::Lg)` is
    /// `padding_edges(Space::Sm, Space::Lg, Space::Sm, Space::Lg)`.
    #[inline]
    pub const fn padding_vh(mut self, vertical: Space, horizontal: Space) -> Self {
        self.padding = neutral_spaces([vertical, horizontal, vertical, horizontal]);
        self
    }

    /// Sets the top padding.
    #[inline]
    pub const fn padding_top(mut self, p: Space) -> Self {
        self.padding[0] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets the right padding.
    #[inline]
    pub const fn padding_right(mut self, p: Space) -> Self {
        self.padding[1] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets the bottom padding.
    #[inline]
    pub const fn padding_bottom(mut self, p: Space) -> Self {
        self.padding[2] = Resolved::<Space>::neutral(p);
        self
    }

    /// Sets the left padding.
    #[inline]
    pub const fn padding_left(mut self, p: Space) -> Self {
        self.padding[3] = Resolved::<Space>::neutral(p);
        self
    }

    // === Resolved Measures ===

    /// The gap between children in logical pixels.
    #[inline]
    pub const fn gap_px(&self) -> f32 {
        self.gap.px()
    }

    /// The gap between rows (flex lines, grid rows) in logical pixels.
    #[inline]
    pub const fn row_gap_px(&self) -> f32 {
        match self.row_gap {
            Some(gap) => gap.px(),
            None => self.gap.px(),
        }
    }

    /// The gap between columns (flex items, grid columns) in logical pixels.
    #[inline]
    pub const fn column_gap_px(&self) -> f32 {
        match self.column_gap {
            Some(gap) => gap.px(),
            None => self.gap.px(),
        }
    }

    /// Padding in logical pixels, [top, right, bottom, left].
    #[inline]
    pub const fn padding_px(&self) -> [f32; 4] {
        px4(&self.padding)
    }

    /// Margin in logical pixels, [top, right, bottom, left].
    #[inline]
    pub const fn margin_px(&self) -> [f32; 4] {
        self.margin
    }

    /// Position insets `[top, right, bottom, left]`.
    #[inline]
    pub const fn insets(&self) -> [Dimension; 4] {
        [
            self.inset_top,
            self.inset_right,
            self.inset_bottom,
            self.inset_left,
        ]
    }

    /// Corner radii in logical pixels, [top-left, top-right, bottom-right,
    /// bottom-left].
    #[inline]
    pub const fn corner_radii_px(&self) -> [f32; 4] {
        px4(&self.corner_radii)
    }

    /// The declared gap step.
    #[inline]
    pub const fn gap_step(&self) -> Space {
        self.gap.step()
    }

    /// The declared row gap step, if the row axis overrides the gap.
    #[inline]
    pub const fn row_gap_step(&self) -> Option<Space> {
        match self.row_gap {
            Some(gap) => Some(gap.step()),
            None => None,
        }
    }

    /// The declared column gap step, if the column axis overrides the gap.
    #[inline]
    pub const fn column_gap_step(&self) -> Option<Space> {
        match self.column_gap {
            Some(gap) => Some(gap.step()),
            None => None,
        }
    }

    /// The declared padding steps, [top, right, bottom, left].
    #[inline]
    pub const fn padding_steps(&self) -> [Space; 4] {
        steps4(&self.padding)
    }

    /// The declared corner radius steps, [top-left, top-right, bottom-right,
    /// bottom-left].
    #[inline]
    pub const fn corner_radius_steps(&self) -> [Radius; 4] {
        steps4(&self.corner_radii)
    }

    /// Sets the corner radii to exact pixel values computed by the engine,
    /// such as a shared-element morph frame.
    #[inline]
    pub(crate) const fn set_corner_radii_px(&mut self, radii: [f32; 4]) {
        self.corner_radii = px_radii(radii);
    }

    /// Builder form of [`set_corner_radii_px`](Self::set_corner_radii_px),
    /// for the engine's own quads, which carry measured radii.
    #[inline]
    pub(crate) const fn with_corner_radii_px(mut self, radii: [f32; 4]) -> Self {
        self.set_corner_radii_px(radii);
        self
    }

    /// Multiplies the resolved corner radii by `factor`, as a render
    /// transform scales the box they round.
    #[inline]
    pub(crate) fn scale_corner_radii(&mut self, factor: f32) {
        self.set_corner_radii_px(self.corner_radii_px().map(|r| r * factor));
    }

    /// Resolves every spacing and radius step against `tokens`.
    ///
    /// The view tree calls this as a view enters it and again when its
    /// tokens change; builders resolve against the neutral tokens.
    pub(crate) fn resolve_design_tokens(&mut self, tokens: &DesignTokens) {
        self.gap.resolve(tokens);
        for gap in [&mut self.row_gap, &mut self.column_gap]
            .into_iter()
            .flatten()
        {
            gap.resolve(tokens);
        }
        for side in &mut self.padding {
            side.resolve(tokens);
        }
        for corner in &mut self.corner_radii {
            corner.resolve(tokens);
        }
    }

    /// Sets overflow handling for child content.
    ///
    /// Controls whether children that extend beyond this View's bounds are visible
    /// or clipped. Essential for scroll containers and fixed-size panels.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Create a clipped container (for scrollable content)
    /// Style::new()
    ///     .width(300.0)
    ///     .height(200.0)
    ///     .overflow(Overflow::Hidden);
    ///
    /// // Allow content to overflow (default behavior)
    /// Style::new()
    ///     .overflow(Overflow::Visible);
    /// ```
    #[inline]
    pub const fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Enables offscreen-texture caching for a `Overflow::Scroll` container.
    ///
    /// Only meaningful when combined with `Overflow::Scroll`. See
    /// [`Style::cache_scroll_content`](Self::cache_scroll_content) for the
    /// trade-offs.
    #[inline]
    pub const fn cache_scroll_content(mut self, enabled: bool) -> Self {
        self.cache_scroll_content = enabled;
        self
    }

    /// Sets a clip shape for children of this view.
    ///
    /// Children are clipped to the specified shape using GPU stencil operations.
    /// The clip shape uses the view's bounds and corner radii.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Circular avatar container
    /// Style::new()
    ///     .size(96.0, 96.0)
    ///     .clip_shape(Shape::Ellipse)
    ///
    /// // Hexagonal clip mask
    /// Style::new()
    ///     .size(100.0, 100.0)
    ///     .clip_shape(Shape::hexagon())
    /// ```
    #[inline]
    pub fn clip_shape(mut self, shape: Shape) -> Self {
        self.clip_shape = Some(shape);
        self
    }

    /// Sets an alpha mask shape for feathered/gradient clipping of children.
    ///
    /// Children are rendered to an offscreen texture, then composited with
    /// the mask shape's smooth SDF falloff. Use [`alpha_mask_feather`](Self::alpha_mask_feather)
    /// to control edge softness.
    ///
    /// For hard-edge clipping, prefer [`clip_shape`](Self::clip_shape) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// Style::new()
    ///     .size(200.0, 200.0)
    ///     .alpha_mask(Shape::Ellipse)
    ///     .alpha_mask_feather(12.0)
    /// ```
    #[inline]
    pub fn alpha_mask(mut self, shape: Shape) -> Self {
        self.alpha_mask = Some(shape);
        self
    }

    /// Sets the feather width for the alpha mask edge in logical pixels.
    ///
    /// Controls how many pixels the mask transitions from opaque to transparent.
    /// Default is 1.0 (anti-aliased edge). Use 0.0 for the sharpest possible
    /// edge, or higher values (8-20) for a soft vignette-like fade.
    #[inline]
    pub fn alpha_mask_feather(mut self, pixels: f32) -> Self {
        self.alpha_mask_feather = pixels;
        self
    }

    /// Enables backdrop blur effect with the specified blur amount.
    ///
    /// This applies a blur to content behind this element, similar to
    /// CSS `backdrop-filter: blur()`.
    #[inline]
    pub const fn backdrop(mut self, blur: f32) -> Self {
        self.backdrop = true;
        self.backdrop_blur = blur;
        self
    }

    /// Ramps the backdrop blur from sharp to the [`backdrop`](Self::backdrop)
    /// radius across the element — `BlurRamp::vertical()` creates a progressive
    /// scrim under a toolbar, sharp at its bottom edge and soft at its top.
    /// Has no effect without `backdrop`.
    pub const fn backdrop_ramp(mut self, ramp: BlurRamp) -> Self {
        self.backdrop_ramp = Some(ramp);
        self
    }

    /// Sets the opacity of everything this view's own box paints
    /// (0.0 = invisible, 1.0 = as painted): fill, image, gradient, border and
    /// shadows fade together. Override-layer opacity (from hover/pressed/
    /// disabled styles) stacks on top.
    #[inline]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    // === Transform Builders ===

    /// Sets the z-index for depth ordering.
    ///
    /// Higher z-index values render on top of lower values. Elements with
    /// equal z-index maintain their tree order (later siblings on top).
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Popup overlay that renders above other content
    /// Style::new()
    ///     .z_index(100.0)
    ///     .background(Color::WHITE);
    ///
    /// // Background element
    /// Style::new()
    ///     .z_index(-1.0)
    ///     .background(Color::GRAY);
    /// ```
    #[inline]
    pub const fn z_index(mut self, z: f32) -> Self {
        self.z_index = z;
        self
    }

    /// Sets horizontal skew/shear for slanted geometry.
    ///
    /// Positive values slant the shape to the right, negative to the left.
    /// A value of 0.3 creates a noticeable slant effect.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.skew_x = skew_x;
        self
    }

    /// Sets rotation angle in radians.
    #[inline]
    pub const fn rotate(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Sets rotation angle in degrees.
    #[inline]
    pub fn rotate_degrees(mut self, degrees: f32) -> Self {
        self.rotation = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Sets both skew and rotation for complex transforms.
    #[inline]
    pub const fn transform(mut self, skew_x: f32, rotation: f32) -> Self {
        self.skew_x = skew_x;
        self.rotation = rotation;
        self
    }

    /// Sets the transform origin as normalized coordinates.
    ///
    /// The origin determines the pivot point for rotation and skew transforms.
    /// Coordinates are normalized where (0,0) is top-left and (1,1) is bottom-right.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal position (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 0.5 = center, 1.0 = bottom)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Rotate around top-left corner (expanding menu effect)
    /// Style::new()
    ///     .transform_origin(0.0, 0.0)
    ///     .rotate_degrees(15.0);
    ///
    /// // Rotate around bottom-center (pendulum effect)
    /// Style::new()
    ///     .transform_origin(0.5, 1.0)
    ///     .rotate_degrees(10.0);
    /// ```
    #[inline]
    pub const fn transform_origin(mut self, x: f32, y: f32) -> Self {
        self.transform_origin = [x, y];
        self
    }

    /// Sets translation offset in pixels.
    ///
    /// Translation is applied after layout, shifting the rendered element
    /// without affecting layout. Useful for hover "lift" or press "push" effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lift element up on hover
    /// StyleOverride::new().translation(0.0, -4.0)
    ///
    /// // Push element down on press
    /// StyleOverride::new().translation(0.0, 2.0)
    /// ```
    #[inline]
    pub const fn translation(mut self, x: f32, y: f32) -> Self {
        self.translation = [x, y];
        self
    }

    /// Sets the cascading subtree scale factor.
    ///
    /// All descendant views' positions, sizes, corner radii, border widths,
    /// and font sizes are multiplied by this factor during rendering. Layout
    /// is not affected — this is a paint-phase-only transform.
    ///
    /// Composes multiplicatively: parent `subtree_scale(2.0)` + child
    /// `subtree_scale(0.5)` = effective 1.0 for grandchildren.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Zoom a canvas container to 150%
    /// Style::new()
    ///     .subtree_scale(1.5)
    ///     .fill()
    /// ```
    #[inline]
    pub const fn subtree_scale(mut self, scale: f32) -> Self {
        self.subtree_scale = scale;
        self
    }

    /// Sets the opacity of this view and its whole subtree.
    ///
    /// See [`subtree_opacity`](Self::subtree_opacity) for how it differs from
    /// the box-only [`opacity`](Self::opacity).
    #[inline]
    pub const fn subtree_opacity(mut self, opacity: f32) -> Self {
        self.subtree_opacity = opacity;
        self
    }

    /// Sets the default text color for this view's text content.
    ///
    /// When set, this overrides the TextContent.color during rendering.
    /// Useful for interactive states that need to change text color on
    /// hover, press, or disabled states.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Change text to white on hover
    /// StyleOverride::new()
    ///     .background(Color::hex(0x3B82F6))
    ///     .text_color(Color::WHITE)
    /// ```
    #[inline]
    pub const fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    // === 3D Transform Builders ===

    /// Sets 3D rotation using the Rotation3D type.
    ///
    /// When set, this takes precedence over the 2D `rotation` field.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Rotation3D};
    ///
    /// // Card flip animation around Y axis
    /// Style::new()
    ///     .rotation_3d(Rotation3D::rotate_y(45.0));
    ///
    /// // Tilted panel
    /// Style::new()
    ///     .rotation_3d(Rotation3D::euler(15.0, 30.0, 0.0));
    /// ```
    #[inline]
    pub const fn rotation_3d(mut self, rotation: Rotation3D) -> Self {
        self.rotation_3d = rotation;
        self
    }

    /// Sets 3D rotation around the Y axis (yaw).
    ///
    /// Convenience method for the common card flip pattern.
    #[inline]
    pub fn rotate_y(mut self, degrees: f32) -> Self {
        self.rotation_3d = Rotation3D::rotate_y(degrees);
        self
    }

    /// Sets 3D rotation around the X axis (pitch).
    ///
    /// Tilts the element forward or backward.
    #[inline]
    pub fn rotate_x(mut self, degrees: f32) -> Self {
        self.rotation_3d = Rotation3D::rotate_x(degrees);
        self
    }

    /// Sets 3D scale factors.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal scale (1.0 = normal)
    /// * `y` - Vertical scale (1.0 = normal)
    /// * `z` - Depth scale (1.0 = normal, affects 3D rotations)
    #[inline]
    pub const fn scale_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.scale_3d = [x, y, z];
        self
    }

    /// Sets uniform 3D scale.
    #[inline]
    pub const fn scale_uniform(mut self, scale: f32) -> Self {
        self.scale_3d = [scale, scale, scale];
        self
    }

    /// Sets the 3D transform origin: x/y normalized (0-1), z in logical px.
    ///
    /// Combines X, Y, and Z components for the pivot point of 3D transforms.
    /// A non-zero z lifts the rotation pivot off the view's plane (CSS
    /// `transform-origin`'s z component, a length — never a percentage).
    #[inline]
    pub const fn transform_origin_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.transform_origin = [x, y];
        self.transform_origin_z = z;
        self
    }

    /// Declares a perspective camera for this view's descendants
    /// (CSS `perspective: <px>` on a container).
    ///
    /// Descendants with 3D rotations foreshorten toward one shared
    /// vanishing point — this view's center unless moved with
    /// [`perspective_origin`](Self::perspective_origin). Distances of
    /// 500–1200 px feel like CSS; smaller exaggerates. Values are clamped
    /// to at least 1 px (a camera on the picture plane has no meaningful
    /// projection).
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::{Rotation3D, Style};
    ///
    /// // Launcher fold: the container declares the camera,
    /// // edge icons rotate away and foreshorten toward its center.
    /// let launcher = Style::new().perspective(800.0);
    /// let folded_icon = Style::new().rotation_3d(Rotation3D::rotate_x(60.0));
    /// ```
    #[inline]
    pub fn perspective(mut self, distance: f32) -> Self {
        self.perspective = Some(distance.max(1.0));
        self
    }

    /// Moves the vanishing point of [`perspective`](Self::perspective),
    /// normalized over this view's rect: (0,0) top-left, (0.5,0.5) center
    /// (default), (1,1) bottom-right (CSS `perspective-origin`).
    #[inline]
    pub const fn perspective_origin(mut self, x: f32, y: f32) -> Self {
        self.perspective_origin = [x, y];
        self
    }

    /// Sets the material ID for shared effects.
    ///
    /// Materials allow multiple elements to share the same visual effects
    /// (border, shadow, gradient, texture, backdrop blur) without duplicating
    /// the data for each quad.
    ///
    /// # Arguments
    ///
    /// * `id` - Material ID from a MaterialCache. 0 = no material.
    #[inline]
    pub const fn material(mut self, id: u32) -> Self {
        self.material_id = id;
        self
    }

    /// Sets an inline material for advanced optical effects.
    ///
    /// This method allows using [`Material`] features (displacement, specular,
    /// inset shadows, dynamic lighting) directly in the View/Style API without
    /// manual pre-registration.
    ///
    /// The material is automatically registered with the compositor during
    /// quad conversion.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, Material, SurfaceEffect, Color};
    ///
    /// // Glass panel with shimmer effect
    /// Style::new()
    ///     .background(Color::WHITE.with_alpha(0.2))
    ///     .corner_radius(Radius::Xl)
    ///     .with_material(
    ///         Material::new()
    ///             .surface_effect(SurfaceEffect::Shimmer, 0.1)
    ///             .specular(0.4, 16.0)
    ///     );
    ///
    /// // Force field button
    /// Style::new()
    ///     .with_material(Material::energy_field());
    /// ```
    #[inline]
    pub fn with_material(mut self, material: Material) -> Self {
        self.inline_material = Some(Box::new(material));
        self
    }

    // === Gradient Builders ===

    /// Sets a linear gradient background.
    ///
    /// When enabled, the gradient replaces the solid background color. The gradient
    /// interpolates linearly between the start and end colors.
    ///
    /// # Arguments
    ///
    /// * `start` - Starting color of the gradient
    /// * `end` - Ending color of the gradient
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Red to blue horizontal gradient
    /// Style::new()
    ///     .gradient(Color::RED, Color::BLUE);
    ///
    /// // Sunset gradient at 45 degrees
    /// Style::new()
    ///     .gradient(Color::linear_rgb(1.0, 0.6, 0.2), Color::linear_rgb(0.8, 0.2, 0.4))
    ///     .gradient_angle_degrees(45.0);
    /// ```
    #[inline]
    pub const fn gradient(mut self, start: Color, end: Color) -> Self {
        self.gradient_start = start;
        self.gradient_end = end;
        self.gradient_enabled = true;
        self.gradient_conic = false;
        self
    }

    /// Sets the gradient angle in radians.
    ///
    /// - 0.0: Left to right
    /// - PI/2: Top to bottom
    /// - PI: Right to left
    /// - 3*PI/2: Bottom to top
    #[inline]
    pub const fn gradient_angle(mut self, radians: f32) -> Self {
        self.gradient_angle = radians;
        self
    }

    /// Sets the gradient angle in degrees.
    ///
    /// - 0: Left to right
    /// - 90: Top to bottom
    /// - 180: Right to left
    /// - 270: Bottom to top
    #[inline]
    pub fn gradient_angle_degrees(mut self, degrees: f32) -> Self {
        self.gradient_angle = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Sets a conic (angular/sweep) gradient from `start` to `end`.
    ///
    /// The gradient sweeps angularly around the element center. Use
    /// `gradient_angle()` to offset the starting position (default: top).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, Color};
    ///
    /// // Spinner trail: transparent → blue sweeping from top
    /// Style::new()
    ///     .conic_gradient(Color::TRANSPARENT, Color::hex(0x007AFF))
    ///     .size(24.0, 24.0);
    /// ```
    #[inline]
    pub const fn conic_gradient(mut self, start: Color, end: Color) -> Self {
        self.gradient_start = start;
        self.gradient_end = end;
        self.gradient_enabled = true;
        self.gradient_conic = true;
        self
    }

    /// Sets the interpolation color space for the simple 2-color gradient.
    ///
    /// Mirrors CSS `linear-gradient(in <space>, …)`:
    /// - [`ColorSpace::LinearSrgb`](crate::ColorSpace::LinearSrgb) — linear
    ///   light (CSS `in srgb-linear`; the default)
    /// - [`ColorSpace::Srgb`](crate::ColorSpace::Srgb) — gamma-encoded (CSS
    ///   `in srgb`, the browser default; use for verbatim CSS ports)
    /// - [`ColorSpace::Oklab`](crate::ColorSpace::Oklab) — perceptually
    ///   uniform (CSS `in oklab`)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // CSS: linear-gradient(in srgb, black, white)
    /// Style::new()
    ///     .gradient(Color::BLACK, Color::WHITE)
    ///     .gradient_color_space(ColorSpace::Srgb);
    /// ```
    #[inline]
    pub const fn gradient_color_space(
        mut self,
        space: crate::backend::gradients::ColorSpace,
    ) -> Self {
        self.gradient_color_space = space;
        self
    }

    /// Disables the gradient, reverting to solid background color.
    #[inline]
    pub const fn no_gradient(mut self) -> Self {
        self.gradient_enabled = false;
        self
    }

    /// Sets an advanced multi-stop gradient from a GradientBuffer.
    ///
    /// Advanced gradients support:
    /// - Any number of color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    /// - Per-stop easing
    ///
    /// # Arguments
    ///
    /// * `gradient_id` - ID returned by [`GradientBuffer::add()`](crate::GradientBuffer::add)
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Style, Color};
    ///
    /// // Create a sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::hex("#FF6B6B"), 0.0)
    ///     .stop(Color::hex("#FFE66D"), 0.5)
    ///     .stop(Color::hex("#845EC2"), 1.0)
    ///     .in_oklab()
    ///     .build();
    ///
    /// // Add to gradient buffer and use in style
    /// let gradient_id = compositor.gradients_mut()
    ///     .expect("compositor initialized")
    ///     .add(sunset);
    ///
    /// Style::new()
    ///     .advanced_gradient(gradient_id)
    ///     .corner_radius(Radius::Xl)
    /// ```
    #[inline]
    pub const fn advanced_gradient(mut self, gradient_id: u32) -> Self {
        self.advanced_gradient_id = gradient_id;
        self.gradient_enabled = true;
        self
    }

    /// Sets an inline multi-stop gradient that is auto-registered during rendering.
    ///
    /// Unlike [`advanced_gradient()`](Self::advanced_gradient), this does not require
    /// pre-registering with a [`GradientBuffer`](crate::GradientBuffer). The gradient
    /// definition is stored on the style and automatically registered when the quad
    /// is converted to a GPU instance.
    ///
    /// This is the preferred way to use multi-stop gradients in widgets and
    /// declarative UI code that doesn't have direct compositor access.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Style, Color};
    ///
    /// let hue_spectrum = Gradient::linear(0.0)
    ///     .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
    ///     .stop(Color::srgb(1.0, 1.0, 0.0), 0.166)
    ///     .stop(Color::srgb(0.0, 1.0, 0.0), 0.333)
    ///     .stop(Color::srgb(0.0, 1.0, 1.0), 0.5)
    ///     .stop(Color::srgb(0.0, 0.0, 1.0), 0.666)
    ///     .stop(Color::srgb(1.0, 0.0, 1.0), 0.833)
    ///     .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
    ///     .build();
    ///
    /// Style::new()
    ///     .inline_gradient(hue_spectrum)
    ///     .height(14.0)
    /// ```
    #[inline]
    pub fn inline_gradient(
        mut self,
        gradient: crate::backend::gradients::GradientDefinition,
    ) -> Self {
        self.inline_gradient = Some(Box::new(gradient));
        self.gradient_enabled = true;
        self
    }

    /// Promotes the simple 2-color gradient to a full `GradientDefinition`
    /// when it needs a non-default interpolation space.
    ///
    /// The GPU's simple gradient path only mixes in linear light; Oklab and
    /// gamma-sRGB interpolation live in the multi-stop sampler, so those
    /// spaces route through it as an equivalent 2-stop definition. Returns
    /// `None` when the simple path already renders this gradient correctly,
    /// or when an advanced/inline gradient takes precedence.
    ///
    /// Under gamma compositing (`blend_space == Srgb`) an unset gradient
    /// space follows the blend space: browsers interpolate default CSS
    /// gradients on encoded values, so that is what "default" means there.
    /// Advanced and inline gradients keep their explicitly authored spaces.
    pub(crate) fn promoted_simple_gradient(
        &self,
        blend_space: crate::backend::BlendSpace,
    ) -> Option<crate::backend::gradients::GradientDefinition> {
        use crate::backend::gradients::{ColorSpace, Gradient};

        let space =
            if self.gradient_color_space == ColorSpace::LinearSrgb && !blend_space.is_linear() {
                ColorSpace::Srgb
            } else {
                self.gradient_color_space
            };

        if !self.gradient_enabled
            || space == ColorSpace::LinearSrgb
            || self.advanced_gradient_id > 0
            || self.inline_gradient.is_some()
        {
            return None;
        }

        let base = if self.gradient_conic {
            // The simple conic path sweeps clockwise from the top, while the
            // multi-stop sampler measures from the +x axis: shift the start
            // by a quarter turn so both render identically.
            Gradient::conic()
                .start_angle((self.gradient_angle + std::f32::consts::FRAC_PI_2).to_degrees())
        } else {
            Gradient::linear(self.gradient_angle.to_degrees())
        };

        let graded = match space {
            ColorSpace::Oklab => base.in_oklab(),
            ColorSpace::Srgb => base.in_srgb(),
            // Unreachable: the guard above returned for the default space.
            ColorSpace::LinearSrgb => return None,
        };

        Some(
            graded
                .stop(self.gradient_start, 0.0)
                .stop(self.gradient_end, 1.0)
                .build(),
        )
    }

    // === Material Builders ===

    /// Applies a texture overlay with the specified blend factor.
    ///
    /// - `texture`: The texture to apply
    /// - `mix`: Blend factor (0.0 = pure color, 1.0 = pure texture)
    #[inline]
    pub const fn texture(mut self, texture: TextureId, mix: f32) -> Self {
        self.texture = texture;
        self.texture_mix = mix;
        self
    }

    /// Applies a grunge/overlay texture with partial opacity.
    ///
    /// This is optimized for textures with alpha channels that act as masks.
    /// The texture's alpha modulates the final opacity for worn/damaged effects.
    #[inline]
    pub const fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        self.texture = texture;
        self.texture_mix = intensity;
        self
    }

    /// Sets texture tiling scale.
    ///
    /// Values > 1.0 tile the texture, values < 1.0 stretch it.
    #[inline]
    pub const fn texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.texture_scale = [scale_x, scale_y];
        self
    }

    /// Sets uniform texture tiling scale.
    #[inline]
    pub const fn texture_tile(mut self, scale: f32) -> Self {
        self.texture_scale = [scale, scale];
        self
    }

    /// Enables or disables template rendering for the texture.
    ///
    /// In template mode, the texture's alpha channel acts as a stencil for the
    /// fill color: `output.rgb = fill_color.rgb`, `output.a = fill_color.a * texture.a`.
    /// This enables icon tinting — rasterize an SVG once in white, then tint to
    /// any color at render time via `background()`.
    #[inline]
    pub const fn texture_template(mut self, template: bool) -> Self {
        self.texture_is_template = template;
        self
    }

    /// Sets how an image texture maps to the view's layout box.
    ///
    /// See [`ImageFit`] for available modes (Cover, Contain, Fill, ScaleDown).
    #[inline]
    pub const fn image_fit(mut self, fit: ImageFit) -> Self {
        self.image_fit = fit;
        self
    }

    /// Sets the texture array layer index.
    ///
    /// When using [`TextureArray`] for batched rendering of many same-sized textures,
    /// this specifies which layer (texture) to sample.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create array for icons
    /// let icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
    /// let sword_layer = icons.add(&queue, &sword_pixels)?;
    /// let shield_layer = icons.add(&queue, &shield_pixels)?;
    ///
    /// // Use layers in quads
    /// let sword_quad = Quad::new()
    ///     .with_texture_layer(sword_layer, 1.0);
    /// ```
    #[inline]
    pub const fn texture_layer(mut self, layer: u32) -> Self {
        self.texture_layer = layer;
        self
    }

    // === Distortion Builders ===

    /// Sets SDF distortion for wobbly/hand-painted edges.
    ///
    /// - 0.0: Crisp, mathematically perfect edges
    /// - 0.5-2.0: Subtle organic wobble
    /// - 3.0+: Pronounced hand-drawn effect
    #[inline]
    pub const fn distortion(mut self, strength: f32) -> Self {
        self.distortion = strength;
        self
    }

    /// Alias for distortion - creates hand-painted edge effect.
    #[inline]
    pub const fn wobbly_edges(mut self, strength: f32) -> Self {
        self.distortion = strength;
        self
    }

    // === Interaction Builders ===

    /// Sets the cursor style when hovering over this view.
    ///
    /// The cursor changes when the pointer hovers over a view, providing
    /// visual feedback about interactive elements.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Clickable button
    /// Style::new()
    ///     .cursor(CursorStyle::Pointer)
    ///     .background(Color::BLUE);
    ///
    /// // Text input field
    /// Style::new()
    ///     .cursor(CursorStyle::Text);
    ///
    /// // Resize handle
    /// Style::new()
    ///     .cursor(CursorStyle::EwResize);
    /// ```
    #[inline]
    pub const fn cursor(mut self, cursor: CursorStyle) -> Self {
        self.cursor = cursor;
        self
    }

    /// Disables pointer events for this view.
    ///
    /// When disabled, this view does not participate in hit testing.
    /// Pointer events pass through to views behind it. This is useful
    /// for visual-only elements like decorations or overlays that
    /// shouldn't block interaction with underlying content.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Visual decoration that doesn't block clicks
    /// Style::new()
    ///     .pointer_events_none()
    ///     .background(Color::RED.with_alpha(0.5));
    ///
    /// // Scrollbar track that lets parent handle events
    /// Style::new()
    ///     .pointer_events_none()
    ///     .background(Color::BLACK.with_alpha(0.1));
    /// ```
    #[inline]
    pub const fn pointer_events_none(mut self) -> Self {
        self.pointer_events = false;
        self
    }

    /// Enables or disables pointer events for this view.
    ///
    /// See [`pointer_events_none`](Self::pointer_events_none) for details.
    #[inline]
    pub const fn pointer_events(mut self, enabled: bool) -> Self {
        self.pointer_events = enabled;
        self
    }

    /// Makes this view and its entire subtree inert (non-interactive).
    ///
    /// An inert subtree is rendered normally but receives no pointer events,
    /// scroll events, or keyboard focus. Unlike [`pointer_events_none`](Self::pointer_events_none),
    /// which only skips the view itself, `inert` cascades to all descendants.
    ///
    /// This is useful for rendering real widgets purely for visual fidelity
    /// (e.g., a design tool canvas) without their internal handlers interfering.
    ///
    /// ```ignore
    /// // Render a widget tree that looks real but can't be interacted with
    /// View::new()
    ///     .style(Style::new().inert())
    ///     .child(interactive_widget_tree)
    /// ```
    #[inline]
    pub const fn inert(mut self) -> Self {
        self.inert = true;
        self
    }

    /// Sets whether this view and its entire subtree are inert.
    ///
    /// See [`inert`](Self::inert) for details.
    #[inline]
    pub const fn set_inert(mut self, inert: bool) -> Self {
        self.inert = inert;
        self
    }

    /// Keeps scrolls that begin inside this view from chaining to scrollers
    /// above it.
    ///
    /// A scroll the scrollers under the pointer decline climbs to the next
    /// scroller up the tree; this ends the climb here. The equivalent of CSS
    /// `overscroll-behavior: contain`.
    ///
    /// ```ignore
    /// // A dialog's list stops at its end instead of scrolling the page.
    /// View::new()
    ///     .style(Style::new().contain_scroll())
    ///     .child(long_list)
    /// ```
    #[inline]
    pub const fn contain_scroll(mut self) -> Self {
        self.contain_scroll = true;
        self
    }

    /// Sets whether scrolls stay inside this view. See
    /// [`contain_scroll()`](Self::contain_scroll).
    #[inline]
    pub const fn set_contain_scroll(mut self, contain: bool) -> Self {
        self.contain_scroll = contain;
        self
    }

    // === Ripple & Reveal Builders ===

    /// Enables a Material Design-style ripple effect on pointer interaction.
    ///
    /// The ripple originates from the click/touch point and expands to fill
    /// the view's bounds, clipped by the element's shape.
    ///
    /// # Arguments
    /// * `color` - Ripple overlay color (typically `theme.text.with_alpha(0.12)`)
    #[inline]
    pub fn ripple(mut self, color: Color) -> Self {
        self.ripple_color = Some(color);
        self
    }

    /// Enables a Windows Fluent-style reveal highlight on hover.
    ///
    /// A soft radial gradient follows the pointer position continuously,
    /// fading when the pointer leaves. Creates interactive, touch-responsive surfaces.
    ///
    /// # Arguments
    /// * `color` - Reveal overlay color (typically `theme.text.with_alpha(0.08)`)
    #[inline]
    pub fn reveal_highlight(mut self, color: Color) -> Self {
        self.reveal_color = Some(color);
        self
    }

    // === Outline Builders ===

    /// Sets the outline (focus ring) properties.
    ///
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    /// Unlike borders, outlines don't affect layout and are commonly used
    /// for focus indicators.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Focus ring for accessibility
    /// Style::new()
    ///     .outline(2.0, Color::hex(0x3B82F6));
    ///
    /// // Thick outline with custom offset
    /// Style::new()
    ///     .outline(3.0, Color::WHITE)
    ///     .outline_offset(4.0);
    /// ```
    #[inline]
    pub const fn outline(mut self, width: f32, color: Color) -> Self {
        self.outline_width = width;
        self.outline_color = color;
        self
    }

    /// Sets the outline width.
    #[inline]
    pub const fn outline_width(mut self, width: f32) -> Self {
        self.outline_width = width;
        self
    }

    /// Sets the outline color.
    #[inline]
    pub const fn outline_color(mut self, color: Color) -> Self {
        self.outline_color = color;
        self
    }

    /// Sets the gap between element border and outline.
    ///
    /// A positive value creates space between the element and its outline.
    /// Defaults to 0.0: the outline hugs the element's edge.
    #[inline]
    pub const fn outline_offset(mut self, offset: f32) -> Self {
        self.outline_offset = offset;
        self
    }

    // === HDR Builders ===

    /// Marks this view as containing HDR content.
    ///
    /// HDR views can contain color values > 1.0 that flow through the
    /// Rgba16Float compositor intermediate and are tone-mapped at the
    /// final output stage. Standard UI views (widgets, text, panels)
    /// don't need this — their values stay in [0,1].
    ///
    /// # Example
    ///
    /// ```ignore
    /// // HDR image preview panel
    /// Style::new()
    ///     .hdr_content(true)
    ///     .exposure(1.5)
    /// ```
    #[inline]
    pub const fn hdr_content(mut self, enabled: bool) -> Self {
        self.hdr_content = enabled;
        self
    }

    /// Sets per-view exposure adjustment in EV stops.
    ///
    /// Applied as `color *= pow(2.0, ev)` in the fragment shader before
    /// compositing. 0.0 = no change, +1.0 = double brightness,
    /// -1.0 = half brightness.
    ///
    /// This is a creative offset — the global `HdrConfig::exposure_ev`
    /// sets the baseline, and this shifts relative to it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Bright accent element (1 stop brighter)
    /// Style::new()
    ///     .hdr_content(true)
    ///     .exposure(1.0)
    ///     .background(Color::linear(2.0, 0.5, 0.1, 1.0))
    /// ```
    #[inline]
    pub const fn exposure(mut self, ev: f32) -> Self {
        self.exposure = ev;
        self
    }

    // === Style Override Application ===

    /// Applies a [`StyleOverride`] with interpolation.
    ///
    /// This is the core method for animated state transitions. It blends
    /// between the base style and the override based on the interpolation
    /// factor `t`.
    ///
    /// # Arguments
    ///
    /// * `override_style` - The style override to apply
    /// * `t` - Interpolation factor (0.0 = base style, 1.0 = fully applied override)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// let base = Style::new().background(Color::BLUE);
    /// let hover = StyleOverride::new().background(Color::hex(0x60A5FA));
    ///
    /// // At t=0.0, returns base style unchanged
    /// let style_0 = base.apply_override(&hover, 0.0);
    ///
    /// // At t=0.5, returns 50% blend
    /// let style_half = base.apply_override(&hover, 0.5);
    ///
    /// // At t=1.0, returns fully overridden style
    /// let style_1 = base.apply_override(&hover, 1.0);
    /// ```
    pub fn apply_override(&self, override_style: &StyleOverride, t: f32) -> Style {
        let mut result = self.with_override_values(override_style, t);
        Adjustments::NONE.then(override_style, t).apply(&mut result);
        result
    }

    /// [`apply_override`](Self::apply_override) without its
    /// [`Adjustments`]: every property the override sets a value for, blended
    /// toward that value by `t`. A chain of overrides applies these one after
    /// another and folds the adjustments separately.
    pub(crate) fn with_override_values(&self, override_style: &StyleOverride, t: f32) -> Style {
        let mut result = self.clone();

        // Visual properties
        if let Some(bg) = override_style.background {
            result.background = result.background.lerp(bg, t);
        }
        if let Some(bw) = override_style.border_width {
            for edge in [
                &mut result.border_top,
                &mut result.border_right,
                &mut result.border_bottom,
                &mut result.border_left,
            ] {
                let (w, c) = edge.unwrap_or((0.0, Color::TRANSPARENT));
                *edge = Some((lerp_f32(w, bw, t), c));
            }
        }
        if let Some(bc) = override_style.border_color {
            for edge in [
                &mut result.border_top,
                &mut result.border_right,
                &mut result.border_bottom,
                &mut result.border_left,
            ] {
                let (w, c) = edge.unwrap_or((0.0, Color::TRANSPARENT));
                *edge = Some((w, c.lerp(bc, t)));
            }
        }
        if let Some(ref target) = override_style.box_shadows {
            result.box_shadows = lerp_shadows(&result.box_shadows, target, t);
        }
        if let Some(ref target) = override_style.filter {
            result.filter = lerp_filter_chain(&result.filter, target, t);
        }
        if let Some(ref target) = override_style.inline_gradient {
            // With no base gradient the view fills flat, so the blend starts
            // from that background flattened into the target's own shape —
            // which also means a solid control can animate into a glossy one.
            let base = match result.inline_gradient.as_deref() {
                Some(base) => base.clone(),
                None => target.flattened_to(result.background),
            };
            result.inline_gradient = Some(Box::new(base.lerp(target, t)));
        }
        if let Some(cr) = override_style.corner_radii_px() {
            result.set_corner_radii_px(lerp_array(result.corner_radii_px(), cr, t));
        }

        // Transform properties
        if let Some(s3d) = override_style.scale_3d {
            result.scale_3d = lerp_array(result.scale_3d, s3d, t);
        }
        if let Some(rot) = override_style.rotation {
            result.rotation = lerp_f32(result.rotation, rot, t);
        }
        if let Some(rot3d) = override_style.rotation_3d {
            result.rotation_3d = result.rotation_3d.slerp(&rot3d, t);
        }
        if let Some(skew) = override_style.skew_x {
            result.skew_x = lerp_f32(result.skew_x, skew, t);
        }
        if let Some(trans) = override_style.translation {
            result.translation = lerp_array(result.translation, trans, t);
        }
        if let Some(ss) = override_style.subtree_scale {
            result.subtree_scale = lerp_f32(result.subtree_scale, ss, t);
        }
        if let Some(so) = override_style.subtree_opacity {
            result.subtree_opacity = lerp_f32(result.subtree_opacity, so, t);
        }

        // Text color. Without a base color there is nothing to lerp from:
        // the override applies once the transition has left rest, and at
        // rest the view keeps its content or inherited color.
        if let Some(tc) = override_style.text_color {
            result.text_color = match result.text_color {
                Some(base) => Some(base.lerp(tc, t)),
                None if t > 0.0 => Some(tc),
                None => None,
            };
        }

        // Backdrop blur
        if let Some(target_blur) = override_style.backdrop_blur {
            let base_blur = if result.backdrop {
                result.backdrop_blur
            } else {
                0.0
            };
            result.backdrop_blur = lerp_f32(base_blur, target_blur, t);
            result.backdrop = result.backdrop_blur > 0.0;
        }

        // Outline properties
        if let Some(ow) = override_style.outline_width {
            result.outline_width = lerp_f32(result.outline_width, ow, t);
        }
        if let Some(oc) = override_style.outline_color {
            result.outline_color = result.outline_color.lerp(oc, t);
        }
        if let Some(oo) = override_style.outline_offset {
            result.outline_offset = lerp_f32(result.outline_offset, oo, t);
        }

        result
    }

    // === Query Methods ===

    /// Returns true if this style's fill is fully opaque (alpha >= 1.0).
    ///
    /// A style is opaque when its background completely blocks content behind it:
    /// - `opacity >= 1.0`, and
    /// - For solid fills: `background.a >= 1.0`
    /// - For gradients: both `gradient_start.a >= 1.0` AND `gradient_end.a >= 1.0`
    ///
    /// This is used by the compositor for automatic occlusion culling -
    /// content behind fully opaque elements can be skipped.
    ///
    /// Note: This does not account for textures with alpha or advanced gradients
    /// with transparent stops. For maximum culling accuracy, ensure textures and
    /// advanced gradients used on opaque backgrounds are themselves opaque.
    #[inline]
    pub fn is_opaque(&self) -> bool {
        if self.opacity < 1.0 {
            return false;
        }
        if self.gradient_enabled {
            // For simple 2-color gradients, both ends must be opaque
            // Advanced gradients (gradient_id != 0) are conservatively treated as non-opaque
            // since we can't easily check all stops
            self.advanced_gradient_id == 0
                && self.gradient_start.a >= 1.0
                && self.gradient_end.a >= 1.0
        } else {
            self.background.a >= 1.0
        }
    }

    /// Returns the maximum corner radius from all four corners.
    ///
    /// Used by occlusion culling to compute the inscribed opaque rectangle
    /// for rounded elements.
    #[inline]
    pub fn max_corner_radius(&self) -> f32 {
        self.corner_radii_px().into_iter().fold(0.0_f32, f32::max)
    }

    /// Computes a hash of all fields that affect scene output (quads and text).
    ///
    /// This is a superset of [`layout_hash`](Self::layout_hash) — it includes every
    /// field that could change the rendered quads or positioned text. Used by
    /// scene fragment caching (Phase 4) to detect when a keyed view's base style
    /// has changed between rebuilds.
    ///
    /// Excludes behavior-only fields that don't affect rendering:
    /// `cursor`, `pointer_events`, `inert`, `contain_scroll`.
    pub fn visual_hash(&self) -> u64 {
        use std::hash::Hasher;

        let mut hasher = crate::hash::FastHasher::default();
        self.hash_placement(&mut hasher);
        self.hash_paint(&mut hasher);
        hasher.finish()
    }

    /// Computes a hash of the fields that decide how this style's quads look,
    /// leaving out those that only decide where they land.
    ///
    /// Two views painted alike hash alike wherever layout places them. The
    /// filter-layer cache keys a subtree on it beside each quad's own size and
    /// position, so copies of one layer at different places share a render.
    pub(crate) fn paint_hash(&self) -> u64 {
        use std::hash::Hasher;

        let mut hasher = crate::hash::FastHasher::default();
        self.hash_paint(&mut hasher);
        hasher.finish()
    }

    /// Hashes the fields that place this style's quads: layout, and the
    /// translation the scene walk adds to their positions.
    fn hash_placement(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        use std::mem::discriminant;

        self.width.layout_hash(hasher);
        self.height.layout_hash(hasher);
        self.min_width.layout_hash(hasher);
        self.min_height.layout_hash(hasher);
        self.max_width.layout_hash(hasher);
        self.max_height.layout_hash(hasher);
        discriminant(&self.flex_direction).hash(hasher);
        discriminant(&self.justify_content).hash(hasher);
        discriminant(&self.align_items).hash(hasher);
        discriminant(&self.align_content).hash(hasher);
        self.align_self.map(|a| discriminant(&a)).hash(hasher);
        self.flex_grow.to_bits().hash(hasher);
        self.flex_shrink.to_bits().hash(hasher);
        self.flex_basis.layout_hash(hasher);
        self.row_gap_px().to_bits().hash(hasher);
        self.column_gap_px().to_bits().hash(hasher);
        discriminant(&self.display).hash(hasher);
        hash_grid_tracks(&self.grid_template_columns, hasher);
        hash_grid_tracks(&self.grid_template_rows, hasher);
        hash_grid_tracks(&self.grid_auto_rows, hasher);
        hash_grid_tracks(&self.grid_auto_columns, hasher);
        discriminant(&self.grid_auto_flow).hash(hasher);
        self.grid_column.layout_hash(hasher);
        self.grid_row.layout_hash(hasher);
        for &m in &self.margin {
            m.to_bits().hash(hasher);
        }
        for p in self.padding_px() {
            p.to_bits().hash(hasher);
        }
        discriminant(&self.position).hash(hasher);
        self.inset_top.layout_hash(hasher);
        self.inset_right.layout_hash(hasher);
        self.inset_bottom.layout_hash(hasher);
        self.inset_left.layout_hash(hasher);
        discriminant(&self.overflow).hash(hasher);
        self.translation[0].to_bits().hash(hasher);
        self.translation[1].to_bits().hash(hasher);
    }

    /// Hashes the fields that decide how this style's quads look.
    fn hash_paint(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        use std::mem::discriminant;

        match &self.deferred_shape {
            Some(DeferredShape::Callout(config)) => {
                1u8.hash(hasher);
                discriminant(&config.edge).hash(hasher);
                config.pointer_height.to_bits().hash(hasher);
            }
            None => {
                0u8.hash(hasher);
            }
        }

        hash_shape(&self.shape, hasher);
        self.stroke_pattern.dash.to_bits().hash(hasher);
        self.stroke_pattern.gap.to_bits().hash(hasher);
        self.stroke_pattern.offset.to_bits().hash(hasher);
        hash_color(&self.background, hasher);
        for r in self.corner_radii_px() {
            r.to_bits().hash(hasher);
        }
        hash_opt_border(&self.border_top, hasher);
        hash_opt_border(&self.border_right, hasher);
        hash_opt_border(&self.border_bottom, hasher);
        hash_opt_border(&self.border_left, hasher);
        self.box_shadows.len().hash(hasher);
        for s in &self.box_shadows {
            hash_shadow(s, hasher);
        }
        self.filter.filters().len().hash(hasher);
        for f in self.filter.filters() {
            hash_filter(f, hasher);
        }
        (self.filter.filter_space as u32).hash(hasher);
        self.opacity.to_bits().hash(hasher);
        self.backdrop.hash(hasher);
        self.backdrop_blur.to_bits().hash(hasher);
        if let Some(ramp) = &self.backdrop_ramp {
            ramp.hash_params(hasher);
        }

        // Transform fields
        self.z_index.to_bits().hash(hasher);
        self.skew_x.to_bits().hash(hasher);
        self.rotation.to_bits().hash(hasher);
        self.transform_origin[0].to_bits().hash(hasher);
        self.transform_origin[1].to_bits().hash(hasher);
        self.subtree_scale.to_bits().hash(hasher);
        self.subtree_opacity.to_bits().hash(hasher);

        // Text color
        match &self.text_color {
            Some(c) => {
                1u8.hash(hasher);
                hash_color(c, hasher);
            }
            None => {
                0u8.hash(hasher);
            }
        }

        // 3D transforms
        hash_rotation3d(&self.rotation_3d, hasher);
        for &s in &self.scale_3d {
            s.to_bits().hash(hasher);
        }
        self.transform_origin_z.to_bits().hash(hasher);
        match self.perspective {
            Some(d) => {
                1u8.hash(hasher);
                d.to_bits().hash(hasher);
            }
            None => 0u8.hash(hasher),
        }
        self.perspective_origin[0].to_bits().hash(hasher);
        self.perspective_origin[1].to_bits().hash(hasher);

        // Materials
        self.material_id.hash(hasher);
        self.inline_material.is_some().hash(hasher);
        // Inline material identity: hash debug repr as a stable fingerprint.
        // Material doesn't implement Hash, but any field change alters Debug output.
        if let Some(ref mat) = self.inline_material {
            format!("{mat:?}").hash(hasher);
        }

        // Gradients
        hash_color(&self.gradient_start, hasher);
        hash_color(&self.gradient_end, hasher);
        self.gradient_angle.to_bits().hash(hasher);
        self.gradient_enabled.hash(hasher);
        self.gradient_conic.hash(hasher);
        (self.gradient_color_space as u32).hash(hasher);
        self.advanced_gradient_id.hash(hasher);
        self.inline_gradient.is_some().hash(hasher);
        if let Some(ref grad) = self.inline_gradient {
            format!("{grad:?}").hash(hasher);
        }
        self.border_gradient.is_some().hash(hasher);
        if let Some(ref grad) = self.border_gradient {
            format!("{grad:?}").hash(hasher);
        }

        // Texture
        self.texture.0.hash(hasher);
        self.texture_mix.to_bits().hash(hasher);
        self.texture_scale[0].to_bits().hash(hasher);
        self.texture_scale[1].to_bits().hash(hasher);
        self.texture_layer.hash(hasher);
        self.texture_is_template.hash(hasher);
        self.texture_is_render_target.hash(hasher);
        discriminant(&self.image_fit).hash(hasher);

        // Distortion
        self.distortion.to_bits().hash(hasher);

        // Ripple/reveal (colors affect quad generation via inject_interaction_effects)
        self.ripple_color.is_some().hash(hasher);
        if let Some(ref c) = self.ripple_color {
            hash_color(c, hasher);
        }
        self.reveal_color.is_some().hash(hasher);
        if let Some(ref c) = self.reveal_color {
            hash_color(c, hasher);
        }

        // Outline
        self.outline_width.to_bits().hash(hasher);
        hash_color(&self.outline_color, hasher);
        self.outline_offset.to_bits().hash(hasher);
        self.outline_only.hash(hasher);

        // Clip properties
        self.clip_shape.is_some().hash(hasher);
        if let Some(ref s) = self.clip_shape {
            hash_shape(s, hasher);
        }
        self.alpha_mask.is_some().hash(hasher);
        if let Some(ref s) = self.alpha_mask {
            hash_shape(s, hasher);
        }
        self.alpha_mask_feather.to_bits().hash(hasher);

        // HDR
        self.hdr_content.hash(hasher);
        self.exposure.to_bits().hash(hasher);
    }

    /// Computes a hash of only the layout-affecting fields.
    ///
    /// This hash captures exactly the fields that flow into `convert_style_to_taffy()`:
    /// dimensions, flex properties, margin, padding, position, insets, overflow,
    /// and deferred_shape (which affects padding via callout pointer).
    ///
    /// Visual-only fields (background, border colors, shadow, opacity, transforms,
    /// textures, gradients, etc.) are deliberately excluded. A hover color change
    /// should NOT trigger layout recalculation.
    ///
    /// Used by incremental layout to skip `set_style()` / `set_children()` on
    /// Taffy nodes whose layout inputs haven't changed.
    pub fn layout_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        use std::mem::discriminant;

        let mut hasher = crate::hash::FastHasher::default();

        // Dimensions
        self.width.layout_hash(&mut hasher);
        self.height.layout_hash(&mut hasher);
        self.min_width.layout_hash(&mut hasher);
        self.min_height.layout_hash(&mut hasher);
        self.max_width.layout_hash(&mut hasher);
        self.max_height.layout_hash(&mut hasher);

        // Flex properties
        discriminant(&self.flex_direction).hash(&mut hasher);
        discriminant(&self.justify_content).hash(&mut hasher);
        discriminant(&self.align_items).hash(&mut hasher);
        discriminant(&self.align_content).hash(&mut hasher);
        self.align_self.map(|a| discriminant(&a)).hash(&mut hasher);
        self.flex_grow.to_bits().hash(&mut hasher);
        self.flex_shrink.to_bits().hash(&mut hasher);
        self.flex_basis.layout_hash(&mut hasher);
        self.row_gap_px().to_bits().hash(&mut hasher);
        self.column_gap_px().to_bits().hash(&mut hasher);

        // Display + grid
        discriminant(&self.display).hash(&mut hasher);
        hash_grid_tracks(&self.grid_template_columns, &mut hasher);
        hash_grid_tracks(&self.grid_template_rows, &mut hasher);
        hash_grid_tracks(&self.grid_auto_rows, &mut hasher);
        hash_grid_tracks(&self.grid_auto_columns, &mut hasher);
        discriminant(&self.grid_auto_flow).hash(&mut hasher);
        self.grid_column.layout_hash(&mut hasher);
        self.grid_row.layout_hash(&mut hasher);

        // Spacing & box model
        discriminant(&self.box_sizing).hash(&mut hasher);
        for &m in &self.margin {
            m.to_bits().hash(&mut hasher);
        }
        for p in self.padding_px() {
            p.to_bits().hash(&mut hasher);
        }
        for b in self.border_widths() {
            b.to_bits().hash(&mut hasher);
        }

        // Position + insets
        discriminant(&self.position).hash(&mut hasher);
        self.inset_top.layout_hash(&mut hasher);
        self.inset_right.layout_hash(&mut hasher);
        self.inset_bottom.layout_hash(&mut hasher);
        self.inset_left.layout_hash(&mut hasher);

        // Overflow (affects Taffy layout behavior)
        discriminant(&self.overflow).hash(&mut hasher);

        // Deferred shape — callout adds implicit padding
        match &self.deferred_shape {
            Some(DeferredShape::Callout(config)) => {
                1u8.hash(&mut hasher);
                discriminant(&config.edge).hash(&mut hasher);
                config.pointer_height.to_bits().hash(&mut hasher);
            }
            None => {
                0u8.hash(&mut hasher);
            }
        }

        hasher.finish()
    }
}

// =============================================================================
// Hashing helpers for visual_hash (private, file-scoped)
// =============================================================================

fn hash_grid_tracks(tracks: &[GridTrack], hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    tracks.len().hash(hasher);
    for track in tracks {
        track.layout_hash(hasher);
    }
}

fn hash_color(c: &Color, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    c.r.to_bits().hash(hasher);
    c.g.to_bits().hash(hasher);
    c.b.to_bits().hash(hasher);
    c.a.to_bits().hash(hasher);
}

/// The adjustments an override makes relative to the style it lands on:
/// brightness and saturation on the fill, and a factor on the opacity.
///
/// Each is a value a later state replaces, as a later state replaces a
/// colour, so a chain of state overrides folds them with
/// [`then`](Self::then) and applies them once, to the style the chain
/// resolves. Applied per override instead, a press would darken the
/// fill its hover had already lightened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Adjustments {
    /// Toward white (positive) or black (negative); 0 changes nothing.
    brightness: f32,
    /// 0 is grey, 1 changes nothing.
    saturation: f32,
    /// Multiplies the style's own opacity; 1 changes nothing.
    opacity: f32,
}

impl Adjustments {
    /// The adjustments of no override.
    pub(crate) const NONE: Self = Self {
        brightness: 0.0,
        saturation: 1.0,
        opacity: 1.0,
    };

    /// These adjustments with `over`'s blended over them by `t`: each one it
    /// sets moves from its value here toward its own.
    pub(crate) fn then(self, over: &StyleOverride, t: f32) -> Self {
        let toward = |from: f32, to: Option<f32>| to.map_or(from, |to| lerp_f32(from, to, t));
        Self {
            brightness: toward(self.brightness, over.brightness),
            saturation: toward(self.saturation, over.saturation),
            opacity: toward(self.opacity, over.opacity),
        }
    }

    /// Applies these adjustments to `style`: brightness to its background
    /// and every gradient it fills with, saturation to its background, and
    /// the factor to its opacity.
    pub(crate) fn apply(self, style: &mut Style) {
        let adj = self.brightness;
        if adj != 0.0 {
            adjust_brightness(&mut style.background, adj);
            if style.gradient_enabled {
                adjust_brightness(&mut style.gradient_start, adj);
                adjust_brightness(&mut style.gradient_end, adj);
            }
            if let Some(gradient) = style.inline_gradient.as_mut() {
                adjust_gradient_brightness(gradient, adj);
            }
            if let Some(gradient) = style.border_gradient.as_mut() {
                adjust_gradient_brightness(gradient, adj);
            }
        }
        if self.saturation != 1.0 {
            let sat = self.saturation;
            let gray = style.background.r * 0.299
                + style.background.g * 0.587
                + style.background.b * 0.114;
            style.background.r = lerp_f32(gray, style.background.r, sat);
            style.background.g = lerp_f32(gray, style.background.g, sat);
            style.background.b = lerp_f32(gray, style.background.b, sat);
        }
        style.opacity *= self.opacity;
    }
}

/// Lightens (`adj > 0`, toward white) or darkens (`adj < 0`, toward black)
/// a straight-alpha color in place. Alpha is preserved.
fn adjust_brightness(color: &mut Color, adj: f32) {
    let target = if adj > 0.0 { 1.0 } else { 0.0 };
    let amount = adj.abs();
    color.r = lerp_f32(color.r, target, amount);
    color.g = lerp_f32(color.g, target, amount);
    color.b = lerp_f32(color.b, target, amount);
}

/// Brightness-adjusts a gradient's stops toward white (`adj > 0`) or black
/// (`adj < 0`), the multi-stop counterpart of [`adjust_brightness`]: stops
/// hold straight alpha, as a flat fill does.
fn adjust_gradient_brightness(
    gradient: &mut crate::backend::gradients::GradientDefinition,
    adj: f32,
) {
    for stop in &mut gradient.stops {
        adjust_brightness(&mut stop.color, adj);
    }
}

fn hash_shadow(s: &Shadow, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    s.offset[0].to_bits().hash(hasher);
    s.offset[1].to_bits().hash(hasher);
    s.blur.to_bits().hash(hasher);
    s.spread.to_bits().hash(hasher);
    hash_color(&s.color, hasher);
    s.inset.hash(hasher);
}

/// Interpolates two box-shadow lists element-wise by position. When the
/// counts differ, the shorter list is padded with transparent copies of the
/// longer list's extra entries (same geometry, alpha 0), so a shadow that
/// exists on one side only fades in or out rather than popping at the
/// midpoint — a focus halo added on selection, say.
pub(crate) fn lerp_shadows(from: &[Shadow], to: &[Shadow], t: f32) -> Vec<Shadow> {
    let transparent = |s: &Shadow| Shadow {
        color: s.color.with_alpha(0.0),
        ..*s
    };
    let pair = |i: usize| match (from.get(i), to.get(i)) {
        (Some(a), Some(b)) => (*a, *b),
        (Some(a), None) => (*a, transparent(a)),
        (None, Some(b)) => (transparent(b), *b),
        (None, None) => unreachable!("index below both lengths"),
    };
    (0..from.len().max(to.len()))
        .map(pair)
        .map(|(a, b)| Shadow {
            offset: lerp_array(a.offset, b.offset, t),
            blur: lerp_f32(a.blur, b.blur, t),
            spread: lerp_f32(a.spread, b.spread, t),
            color: a.color.lerp(b.color, t),
            // `inset` is discrete; snap at the midpoint.
            inset: if t < 0.5 { a.inset } else { b.inset },
        })
        .collect()
}

/// Interpolates two filter chains. Chains of equal length whose ops pairwise
/// share a variant blend field-wise, so an animating blur radius or a moving
/// progressive-blur ramp tweens; any other pair has no in-between and swaps
/// discretely at the midpoint.
pub(crate) fn lerp_filter_chain(from: &FilterChain, to: &FilterChain, t: f32) -> FilterChain {
    let (a, b) = (from.filters(), to.filters());
    if a.len() != b.len() {
        return if t < 0.5 { from.clone() } else { to.clone() };
    }
    let mut blended = Vec::with_capacity(a.len());
    for (fa, fb) in a.iter().zip(b) {
        match lerp_filter(fa, fb, t) {
            Some(f) => blended.push(f),
            None => return if t < 0.5 { from.clone() } else { to.clone() },
        }
    }
    FilterChain::from(blended).filter_space(if t < 0.5 {
        from.filter_space
    } else {
        to.filter_space
    })
}

/// Field-wise blend of two filters of the same variant, or `None` when the
/// variants differ.
fn lerp_filter(a: &Filter, b: &Filter, t: f32) -> Option<Filter> {
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Some(match (*a, *b) {
        (Filter::Brightness(x), Filter::Brightness(y)) => Filter::Brightness(mix(x, y)),
        (Filter::Contrast(x), Filter::Contrast(y)) => Filter::Contrast(mix(x, y)),
        (Filter::Saturate(x), Filter::Saturate(y)) => Filter::Saturate(mix(x, y)),
        (Filter::Grayscale(x), Filter::Grayscale(y)) => Filter::Grayscale(mix(x, y)),
        (Filter::Sepia(x), Filter::Sepia(y)) => Filter::Sepia(mix(x, y)),
        (Filter::HueRotate(x), Filter::HueRotate(y)) => Filter::HueRotate(mix(x, y)),
        (Filter::Invert(x), Filter::Invert(y)) => Filter::Invert(mix(x, y)),
        (Filter::Blur(x), Filter::Blur(y)) => Filter::Blur(mix(x, y)),
        (
            Filter::ProgressiveBlur {
                sigma: sa,
                ramp: ra,
            },
            Filter::ProgressiveBlur {
                sigma: sb,
                ramp: rb,
            },
        ) => Filter::ProgressiveBlur {
            sigma: mix(sa, sb),
            ramp: BlurRamp::lerp(&ra, &rb, t),
        },
        (
            Filter::DropShadow {
                offset: oa,
                blur: ba,
                color: ca,
            },
            Filter::DropShadow {
                offset: ob,
                blur: bb,
                color: cb,
            },
        ) => Filter::DropShadow {
            offset: [mix(oa[0], ob[0]), mix(oa[1], ob[1])],
            blur: mix(ba, bb),
            color: ca.lerp(cb, t),
        },
        (Filter::ColorMatrix(ma), Filter::ColorMatrix(mb)) => {
            let mut m = ma;
            for (row, brow) in m.matrix.iter_mut().zip(mb.matrix) {
                for (c, bc) in row.iter_mut().zip(brow) {
                    *c = mix(*c, bc);
                }
            }
            for (o, bo) in m.offset.iter_mut().zip(mb.offset) {
                *o = mix(*o, bo);
            }
            Filter::ColorMatrix(m)
        }
        _ => return None,
    })
}

/// Hashes a filter into the visual hash so a filter change re-renders (and, with
/// Phase B, invalidates the layer cache). Variants are distinguished by
/// discriminant; floats hash by bit pattern, matching the other visual fields.
fn hash_filter(f: &Filter, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::mem::discriminant;
    discriminant(f).hash(hasher);
    match *f {
        Filter::Brightness(v)
        | Filter::Contrast(v)
        | Filter::Saturate(v)
        | Filter::Grayscale(v)
        | Filter::Sepia(v)
        | Filter::HueRotate(v)
        | Filter::Invert(v)
        | Filter::Blur(v) => v.to_bits().hash(hasher),
        Filter::ColorMatrix(m) => {
            for row in m.matrix {
                for c in row {
                    c.to_bits().hash(hasher);
                }
            }
            for o in m.offset {
                o.to_bits().hash(hasher);
            }
        }
        Filter::DropShadow {
            offset,
            blur,
            color,
        } => {
            offset[0].to_bits().hash(hasher);
            offset[1].to_bits().hash(hasher);
            blur.to_bits().hash(hasher);
            hash_color(&color, hasher);
        }
        Filter::ProgressiveBlur { sigma, ramp } => {
            sigma.to_bits().hash(hasher);
            ramp.hash_params(hasher);
        }
    }
}

fn hash_opt_border(b: &Option<(f32, Color)>, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    match b {
        Some((w, c)) => {
            1u8.hash(hasher);
            w.to_bits().hash(hasher);
            hash_color(c, hasher);
        }
        None => 0u8.hash(hasher),
    }
}

fn hash_shape(s: &Shape, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::mem::discriminant;
    discriminant(s).hash(hasher);
    match s {
        Shape::RoundedRect | Shape::Ellipse => {}
        Shape::Line {
            start,
            end,
            cap,
            thickness,
        } => {
            start.0.to_bits().hash(hasher);
            start.1.to_bits().hash(hasher);
            end.0.to_bits().hash(hasher);
            end.1.to_bits().hash(hasher);
            discriminant(cap).hash(hasher);
            thickness.to_bits().hash(hasher);
        }
        Shape::Polygon(poly) => {
            poly.count.hash(hasher);
            for i in 0..(poly.count as usize) {
                poly.vertices[i].0.to_bits().hash(hasher);
                poly.vertices[i].1.to_bits().hash(hasher);
                poly.radii[i].to_bits().hash(hasher);
            }
        }
        Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
        } => {
            start_angle.to_bits().hash(hasher);
            sweep_angle.to_bits().hash(hasher);
            inner_radius.to_bits().hash(hasher);
            outer_radius.to_bits().hash(hasher);
        }
    }
}

fn hash_rotation3d(r: &Rotation3D, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::mem::discriminant;
    discriminant(r).hash(hasher);
    match r {
        Rotation3D::None => {}
        Rotation3D::AxisAngle { axis, degrees } => {
            for &a in axis {
                a.to_bits().hash(hasher);
            }
            degrees.to_bits().hash(hasher);
        }
        Rotation3D::Euler { x, y, z } => {
            x.to_bits().hash(hasher);
            y.to_bits().hash(hasher);
            z.to_bits().hash(hasher);
        }
        Rotation3D::Quaternion(q) => {
            for &v in q {
                v.to_bits().hash(hasher);
            }
        }
    }
}

#[cfg(test)]
#[path = "../style_tests.rs"]
mod style_tests;

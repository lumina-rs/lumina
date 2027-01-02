//! The fundamental building block of UI composition.

use std::any::Any;
use std::borrow::Cow;

use crate::a11y::{AccessibilityAttrs, Live, Role};
use crate::api::events::{
    Event, EventResult, FilterResult, KeyEvent, MagnifyEvent, PointerEvent, ScrollEvent,
    StandardCommand,
};
use crate::api::ime::ImeEvent;
use crate::api::scroll_timeline::{ScrollKeyframes, ScrollTimeline};
use crate::api::style::StyleOverride;
use crate::api::text_content::{
    FontFeatures, FontStyle, FontVariations, FontWeight, RichText, StyledSpan, TextAlign,
    TextContent, TextOutline, TextOverflow, TextShadow, TextValign, VibrantTextConfig,
};
use crate::api::transition::Transition;
use crate::api::{
    ChildAnimation, Color, ForeignTextureId, GpuCanvas, PanGesture, PanPhase, Shape,
    SizeTransition, Style, TextureId, ViewPresence, ViewTransition,
};

mod interaction;
#[cfg(test)]
mod tests;
mod text_and_a11y;
mod types;

pub use types::{
    CommandHandler, ContinuousAnimation, EventFilterHandler, EventHandlers, FocusHandler,
    ImeHandler, InteractionState, InteractionStateSet, InteractiveStyles, KeyHandler,
    MagnifyHandler, PointerHandler, ScrollHandler, TransitionContent,
};

/// A view in the UI hierarchy.
///
/// Views are the fundamental building blocks for composing user interfaces.
/// Each view can have styling, children, and event handlers.
///
/// # Stylized Effects Example
/// ```ignore
/// // Slanted menu item (dynamic UI style)
/// View::new()
///     .style(Style::new()
///         .background(Color::linear_rgb(0.9, 0.1, 0.1))
///         .skew(0.3)
///         .corner_radius(Radius::Sm))
///
/// // Aged parchment panel (ornate/weathered style)
/// View::new()
///     .style(Style::new()
///         .background(Color::linear_rgb(0.95, 0.9, 0.8))
///         .grunge_texture(TextureId(1), 0.4)
///         .wobbly_edges(1.5))
/// ```
///
/// # Event Handling
/// ```ignore
/// View::new()
///     .on_click_event(|e| {
///         println!("Clicked at ({}, {})", e.x, e.y);
///         EventResult::Consume
///     })
///     .on_pointer_down(|_| EventResult::ConsumeAndCapture)
///     .on_pointer_up(|_| EventResult::Release)
/// ```
pub struct View {
    /// Unique identifier for this view (ephemeral, changes on rebuild)
    pub(crate) id: ViewId,
    /// Stable key for identity across rebuilds (user-provided)
    ///
    /// Unlike `id`, keys are stable across tree rebuilds. ViewTree uses keys to:
    /// - Transfer interaction state (hover, focus, pressed) to rebuilt views
    /// - Enable O(1) lookup via `ViewTree::view_by_key()`
    /// - Support external maps that persist across rebuilds
    pub(crate) key: Option<Cow<'static, str>>,
    /// Shared-element identity for hero morphs: views carrying the same id in
    /// the old and new tree of an armed rebuild (or across a screen
    /// transition) morph from one to the other.
    pub(crate) transition_id: Option<Cow<'static, str>>,
    /// How this endpoint's subtree content behaves during a hero morph
    /// (cross-fade vs per-frame relayout). Only consulted on a view that also
    /// carries a [`transition_id`](Self::transition_id). Default:
    /// [`CrossFade`](TransitionContent::CrossFade).
    pub(crate) transition_content: TransitionContent,
    /// Style properties
    pub(crate) style: Style,
    /// Child views
    pub(crate) children: Vec<View>,
    /// Text content for this view (used for layout intrinsic sizing and rendering).
    /// Boxed so views without text do not pay for `TextContent` inline on the stack.
    pub(crate) text_content: Option<Box<TextContent>>,
    /// Accessibility attributes for screen readers (requires `a11y` feature).
    /// Boxed and lazily allocated so plain container views carry a single pointer.
    pub(crate) a11y: Option<Box<AccessibilityAttrs>>,
    /// Optional event handlers (None for most views to save memory)
    pub(crate) handlers: Option<Box<EventHandlers>>,
    /// Optional responder-chain command handler (`View::on_command`).
    /// Double-boxed so views without a command handler pay a single null pointer
    /// and `EventHandlers` keeps its public field layout intact.
    pub(crate) command_handler: Option<Box<CommandHandler>>,
    /// Interactive state styles (None for non-interactive views to save memory)
    ///
    /// NOTE: The actual interaction state (hovered, focused, pressed, selected, disabled)
    /// is NOT stored here. ViewTree owns all interaction state for consistency and to
    /// allow runtime mutation without tree rebuild.
    pub(crate) interactive: Option<Box<InteractiveStyles>>,

    // === Focus Navigation ===
    /// Tab index for keyboard navigation order.
    /// - None: Use tree traversal order (default)
    /// - Some(n) where n >= 0: Custom order (lower numbers first)
    /// - Some(-1): Excluded from tab order but still focusable programmatically
    pub(crate) tab_index: Option<i32>,
    /// Focus group for spatial navigation (path-based hierarchy).
    /// Examples: "toolbar", "toolbar/formatting", "sidebar/nav"
    pub(crate) focus_group: Option<String>,
    /// Explicit focusability override.
    /// - None: Infer from handlers/role (default)
    /// - Some(true): Force focusable
    /// - Some(false): Never focusable (decorative elements)
    pub(crate) focusable: Option<bool>,

    /// Content type declared for platform text input (None for views that
    /// aren't editable text). Read from the focused view into
    /// [`PlatformOutput`](crate::api::PlatformOutput) so platform drivers can
    /// configure keyboards, assistive typing, and password isolation.
    pub(crate) ime_content: Option<crate::api::ime::ImeContentType>,

    /// User-defined extension data, one entry per type. Lumina does not
    /// interpret this. Libraries like lumina-ui use it to attach
    /// component-specific registrations; independent subsystems (a tooltip,
    /// a back handler) can coexist on one view because entries are keyed by
    /// type. Boxed Vec so the common no-data view pays one pointer
    /// (`Option<Vec>` would cost three words per view).
    #[expect(clippy::box_collection)]
    pub(crate) user_data: Option<Box<Vec<Box<dyn Any>>>>,

    // === Drag and Drop ===
    /// Drag-and-drop configuration (None for most views to save memory).
    /// Contains drag source and/or drop target registrations.
    pub(crate) drag: Option<Box<crate::api::drag::DragConfig>>,

    /// Pan-gesture registration (None for most views to save memory). Read by
    /// the engine recognizer, which arms on pointer-down via ancestor scan.
    pub(crate) pan: Option<Box<crate::api::gesture::PanConfig>>,

    /// Explicit hit-test opt-in. Marks this view as an interaction target even
    /// when it declares no interactive styles, handlers, user data, or drag —
    /// for views that drive their own interaction (e.g. ripples resolved
    /// through [`InteractionContext`](crate::layout::InteractionContext) by
    /// key) and would otherwise be invisible to `is_interactive()` hit-test
    /// bubbling. Set by [`hit_testable`](Self::hit_testable).
    pub(crate) hit_testable: bool,

    /// Whether descendants that [`follow_group`](Self::follow_group) take
    /// their state from this view. Set by
    /// [`interaction_group`](Self::interaction_group).
    pub(crate) interaction_group: bool,

    /// Scroll progress source, evaluated by the tree after layout each frame.
    /// Boxed: most views carry none.
    pub(crate) scroll_timeline: Option<Box<ScrollTimeline>>,

    /// Style stops interpolated by this view's scroll progress. Set without a
    /// timeline, they follow [`ScrollTimeline::scroll`].
    pub(crate) scroll_keyframes: Option<Box<ScrollKeyframes>>,

    /// Continuous animation for this view (None for most views to save memory).
    /// Evaluated during quad generation each frame without view rebuilds.
    pub(crate) animation: Option<ContinuousAnimation>,

    /// The foreign texture this view shows. Its image is already in `style`;
    /// this marks the view as content that changes without a rebuild, so the
    /// tree never serves it from a content cache.
    pub(crate) foreign_texture_id: Option<ForeignTextureId>,

    /// Layout-managed GPU canvas whose backing texture is allocated, resized,
    /// and painted by Lumina's post-layout resolve and frame-present passes.
    pub(crate) gpu_canvas: Option<GpuCanvas>,

    /// SVG source rasterized at the laid-out size by the post-layout resolve
    /// pass (boxed; None for most views to keep `View` compact).
    #[cfg(feature = "svg")]
    pub(crate) svg_image: Option<Box<SvgImageSource>>,

    /// Encoded raster image decoded by the post-layout resolve pass (None for
    /// most views to save memory).
    #[cfg(feature = "raster-images")]
    pub(crate) raster_image: Option<RasterImageSource>,
    /// Whether an animated [`raster_image`](Self::raster_image) plays (default `true`).
    #[cfg(feature = "raster-images")]
    pub(crate) raster_image_playing: bool,
    /// Optional repeat override for an animated [`raster_image`](Self::raster_image).
    #[cfg(feature = "raster-images")]
    pub(crate) raster_image_loop_mode: Option<crate::backend::textures::LoopMode>,
    /// Encoded raster mask image decoded by the post-layout resolve pass and
    /// written into `style.effects.texture_mask` (boxed; None for most views).
    #[cfg(feature = "raster-images")]
    pub(crate) raster_mask_image: Option<Box<RasterImageSource>>,

    /// Presence/layout animation configuration (boxed; `None` for the vast
    /// majority of views). Set by [`animate_children`](Self::animate_children)
    /// on a container, or by the per-child override builders. The engine reads
    /// it during presence reconciliation.
    pub(crate) presence: Option<Box<ViewPresence>>,

    /// View-based mask subtree and configuration (boxed; `None` for most views).
    /// Set by [`mask`](Self::mask) or [`mask_with`](Self::mask_with).
    pub(crate) view_mask: Option<Box<crate::api::ViewMask>>,
}

/// Unique identifier for a view in the view graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ViewId(pub u64);

/// An SVG source rasterized at the view's laid-out size.
///
/// Set by [`View::svg_image`]. After layout, the image resolve pass
/// (`Renderer::resolve_images` / `HeadlessContext::resolve_images`)
/// rasterizes the SVG at the node's physical pixel size, caches the result by
/// content and size, and writes the texture into the view's style — so the
/// image is crisp at any display size and DPI.
#[cfg(feature = "svg")]
#[derive(Debug, Clone)]
pub struct SvgImageSource {
    /// Raw SVG bytes (UTF-8 XML).
    pub data: std::sync::Arc<[u8]>,
    /// Hash of `data`, computed once at construction. The rasterization cache
    /// key, so equal content shares textures regardless of allocation.
    pub hash: u64,
    /// Monochrome template: the SVG's alpha acts as a stencil and the tint
    /// comes from the view's `background` color (pass white-filled bytes).
    pub template: bool,
}

/// Encoded raster image bytes (PNG, JPEG, WebP, ...) shown by a view.
///
/// Set by [`View::raster_image`]. After layout, the image resolve pass
/// (`Renderer::resolve_images` / `HeadlessContext::resolve_images`) decodes
/// and uploads the bytes once, caches the texture by content, and writes it
/// into the view's style. Unlike an SVG, a decoded bitmap is size-independent,
/// so the cache key is the content alone and the texture carries mipmaps for
/// display at any size.
#[cfg(feature = "raster-images")]
#[derive(Debug, Clone)]
pub struct RasterImageSource {
    /// The encoded image file contents.
    pub data: std::sync::Arc<[u8]>,
    /// Hash of `data`, computed once at construction. The texture cache key,
    /// so equal content shares a texture regardless of allocation.
    pub hash: u64,
}

/// Content hash of an image source's bytes: the cache key for the texture the
/// resolve pass produces from them.
#[cfg(any(feature = "svg", feature = "raster-images"))]
fn content_hash(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = crate::hash::FastHasher::default();
    data.hash(&mut hasher);
    hasher.finish()
}

/// Recursively resolves design tokens across an unmounted mask subtree.
fn resolve_mask_tokens_recursive(view: &mut View, tokens: &crate::api::design::DesignTokens) {
    view.resolve_design_tokens(tokens);
    for child in &mut view.children {
        resolve_mask_tokens_recursive(child, tokens);
    }
}

impl View {
    /// Resolves this view's design-token steps against `tokens`: its text
    /// tier, its style's spacing and radii, and every override that can
    /// replace them. Descendants are the caller's walk.
    pub(crate) fn resolve_design_tokens(&mut self, tokens: &crate::api::design::DesignTokens) {
        if let Some(tc) = self.text_content.as_mut() {
            tc.resolve(tokens);
        }
        self.style.resolve_design_tokens(tokens);
        if let Some(interactive) = self.interactive.as_mut() {
            interactive.resolve_design_tokens(tokens);
        }
        if let Some(keyframes) = self.scroll_keyframes.as_mut() {
            keyframes.resolve_design_tokens(tokens);
        }
        if let Some(over) = self.drag.as_mut().and_then(|d| d.drag_over_style.as_mut()) {
            over.resolve_design_tokens(tokens);
        }
        if let Some(mask_view) = self.view_mask.as_deref_mut().and_then(|m| m.view.as_mut()) {
            resolve_mask_tokens_recursive(mask_view, tokens);
        }
    }

    /// Creates a new empty view.
    pub fn new() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            id: ViewId(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
            key: None,
            transition_id: None,
            transition_content: TransitionContent::default(),
            style: Style::new(),
            children: Vec::new(),
            text_content: None,
            a11y: None,
            handlers: None,
            command_handler: None,
            interactive: None,
            tab_index: None,
            focus_group: None,
            focusable: None,
            ime_content: None,
            user_data: None,
            drag: None,
            pan: None,
            animation: None,
            foreign_texture_id: None,
            gpu_canvas: None,
            #[cfg(feature = "svg")]
            svg_image: None,
            #[cfg(feature = "raster-images")]
            raster_image: None,
            #[cfg(feature = "raster-images")]
            raster_image_playing: true,
            #[cfg(feature = "raster-images")]
            raster_image_loop_mode: None,
            #[cfg(feature = "raster-images")]
            raster_mask_image: None,
            presence: None,
            view_mask: None,
            hit_testable: false,
            interaction_group: false,
            scroll_timeline: None,
            scroll_keyframes: None,
        }
    }

    /// Sets the style for this view.
    ///
    /// If [`View::text_color`](Self::text_color) was already called on this
    /// view and `style.text_color` is `None`, the previously set text color is
    /// preserved so builder chains can put `.text_color(...)` before or after
    /// `.style(...)` freely.
    #[inline]
    pub fn style(mut self, mut style: Style) -> Self {
        if style.text_color.is_none() {
            style.text_color = self.style.text_color;
        }
        self.style = style;
        self
    }

    /// Modifies the style using a closure (fluent pattern).
    ///
    /// # Example
    /// ```ignore
    /// View::new()
    ///     .with_style(|s| s
    ///         .background(Color::RED)
    ///         .skew(0.2)
    ///         .grunge_texture(TextureId(1), 0.3))
    /// ```
    #[inline]
    pub fn with_style<F>(mut self, f: F) -> Self
    where
        F: FnOnce(Style) -> Style,
    {
        self.style = f(self.style);
        self
    }

    // === View Recycling ===

    /// Resets this view to a fresh state without deallocating backing storage.
    ///
    /// This is the core of view recycling: heap allocations for `children` (Vec),
    /// `handlers` (Box), `interactive` (Box), and other optional fields retain
    /// their capacity so that subsequent builder calls avoid the allocator entirely.
    ///
    /// After reset, the view is equivalent to `View::new()` for all observable
    /// behavior, but reuses existing heap allocations.
    pub fn reset(&mut self) {
        // Assign a fresh unique ID
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        self.id = ViewId(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed));

        self.key = None;
        self.style = Style::new();
        self.children.clear(); // Retains Vec capacity
        self.text_content = None;
        self.a11y = None;

        // These must be set to None (not cleared-in-place) because
        // is_interactive() checks is_some(), and a recycled view must
        // not appear interactive until handlers are explicitly re-added.
        // The Box allocations are lost, but ensure_handlers()/ensure_interactive()
        // will allocate fresh ones when needed. The primary allocation savings
        // come from the children Vec capacity and the View struct itself.
        self.handlers = None;
        self.command_handler = None;
        self.interactive = None;

        self.tab_index = None;
        self.focus_group = None;
        self.focusable = None;
        self.user_data = None;
        self.drag = None;
        self.animation = None;
        self.foreign_texture_id = None;
        self.clear_media_sources();
        #[cfg(feature = "raster-images")]
        {
            self.raster_mask_image = None;
        }
        self.presence = None;
        self.view_mask = None;
        self.scroll_timeline = None;
        self.scroll_keyframes = None;
    }

    // === Direct Style Shortcuts ===

    /// Sets the background color directly.
    #[inline]
    pub fn background(mut self, color: Color) -> Self {
        self.style.background = color;
        self
    }

    /// Sets the compositing blend mode (CSS `mix-blend-mode`).
    #[inline]
    pub fn blend_mode(mut self, mode: crate::api::BlendMode) -> Self {
        self.style = self.style.blend_mode(mode);
        self
    }

    /// Sets the layout and text direction for this view subtree.
    ///
    /// Leaving direction unset inherits from the parent (defaulting to
    /// [`ResolvedDirection::Ltr`](crate::api::ResolvedDirection::Ltr) at the root).
    #[inline]
    pub fn direction(mut self, dir: crate::api::Direction) -> Self {
        self.style = self.style.direction(dir);
        self
    }

    /// Sets horizontal skew for slanted geometry.
    #[inline]
    pub fn skew(mut self, skew_x: f32) -> Self {
        self.style.skew_x = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub fn rotate(mut self, radians: f32) -> Self {
        self.style.rotation = radians;
        self
    }

    // === Flex Layout Shorthands ===

    /// Sets the view's width to `100%` of its parent.
    ///
    /// Equivalent to `.with_style(|s| s.width_percent(100.0))`.
    #[inline]
    pub fn fill_width(mut self) -> Self {
        self.style = self.style.width_percent(100.0);
        self
    }

    /// Sets the view's height to `100%` of its parent.
    ///
    /// Equivalent to `.with_style(|s| s.height_percent(100.0))`.
    #[inline]
    pub fn fill_height(mut self) -> Self {
        self.style = self.style.height_percent(100.0);
        self
    }

    /// Sets the view's width to `fit-content` ([`Dimension::FitContent`](crate::api::Dimension::FitContent)).
    ///
    /// Shrink-wraps to content width without stretching in a column container
    /// while preserving cross-axis alignment in rows. Equivalent to
    /// `.with_style(|s| s.width_fit_content())`.
    #[inline]
    pub fn fit_width(mut self) -> Self {
        self.style = self.style.width_fit_content();
        self
    }

    /// Sets the view's height to `fit-content` ([`Dimension::FitContent`](crate::api::Dimension::FitContent)).
    ///
    /// Equivalent to `.with_style(|s| s.height_fit_content())`.
    #[inline]
    pub fn fit_height(mut self) -> Self {
        self.style = self.style.height_fit_content();
        self
    }

    /// Grows this view to fill remaining main-axis space while allowing it to
    /// shrink below its content's intrinsic width.
    ///
    /// Equivalent to `.with_style(|s| s.flex_grow(1.0).min_width(0.0))`.
    #[inline]
    pub fn flex_fill(mut self) -> Self {
        self.style = self.style.flex_grow(1.0).min_width(0.0);
        self
    }

    /// Prevents this view from shrinking along its flex container's main axis.
    ///
    /// Equivalent to `.with_style(|s| s.flex_shrink(0.0))`.
    #[inline]
    pub fn no_shrink(mut self) -> Self {
        self.style = self.style.flex_shrink(0.0);
        self
    }

    /// Configures this view as a scrollable/stretchable column pane: full
    /// width, growing vertically to fill available space while allowing height
    /// to shrink below intrinsic content height.
    ///
    /// Equivalent to `.with_style(|s| s.width_percent(100.0).flex_grow(1.0).min_height(0.0))`.
    #[inline]
    pub fn fill_pane(mut self) -> Self {
        self.style = self
            .style
            .width_percent(100.0)
            .flex_grow(1.0)
            .min_height(0.0);
        self
    }

    /// Sets a continuous animation for this view.
    ///
    /// Continuous animations are evaluated during quad generation each frame,
    /// modifying style properties (rotation, opacity, scale) without rebuilding
    /// the view tree.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Spinning loading indicator
    /// View::new()
    ///     .animate(ContinuousAnimation::Rotate(1.0))
    ///
    /// // Pulsing notification dot
    /// View::new()
    ///     .animate(ContinuousAnimation::Pulse {
    ///         frequency: 1.5, min: 0.3, max: 1.0,
    ///     })
    /// ```
    #[inline]
    pub fn animate(mut self, animation: ContinuousAnimation) -> Self {
        self.animation = Some(animation);
        self
    }

    // === Presence & Layout Animation ===

    /// Lazily allocates and returns this view's mutable presence config.
    fn presence_mut(&mut self) -> &mut ViewPresence {
        self.presence.get_or_insert_with(Box::default)
    }

    /// Auto-animates enter, exit, and layout-move for all keyed direct children.
    ///
    /// Each keyed direct child of this container becomes presence-managed across
    /// rebuilds: a newly-appearing key animates in from [`spec.enter`](ChildAnimation::enter),
    /// a disappearing key leaves a ghost that animates out via
    /// [`spec.exit`](ChildAnimation::exit), and — when
    /// [`spec.layout`](ChildAnimation::layout) is set — survivors glide (FLIP) to
    /// their new laid-out slots. Children opt out or override individually with
    /// [`transition_in`](Self::transition_in) / [`transition_out`](Self::transition_out)
    /// / [`animate_layout`](Self::animate_layout).
    pub fn animate_children(mut self, spec: ChildAnimation) -> Self {
        self.presence_mut().child_animation = Some(spec);
        self
    }

    /// Overrides the container's enter transition for this child.
    pub fn transition_in(mut self, transition: ViewTransition) -> Self {
        self.presence_mut().transition_in = Some(transition);
        self
    }

    /// Overrides the container's exit transition for this child.
    pub fn transition_out(mut self, transition: ViewTransition) -> Self {
        self.presence_mut().transition_out = Some(transition);
        self
    }

    /// Opts this child into or out of FLIP layout animation, overriding the
    /// container's [`ChildAnimation::layout`] setting.
    pub fn animate_layout(mut self, on: bool) -> Self {
        self.presence_mut().animate_layout = Some(on);
        self
    }

    /// This view's laid-out size moves to each new value on a spring instead
    /// of jumping, and the views that reflow around it move with it. Uses the
    /// ambient motion profile's spring.
    ///
    /// What springs is the resolved size in pixels, so the old and new sizes
    /// may come from different units: a pane going from `width_percent(60.0)`
    /// to `width(0.0)` moves between the two pixel widths they resolve to.
    /// While the spring runs, the view is laid out at the spring's size and
    /// the tree is laid out again around it every frame.
    ///
    /// The spring is kept by the view's key, so give it a declared
    /// [`key`](Self::key) if a rebuild can move it in the tree. A view's first
    /// frame is at its natural size: arriving is
    /// [`animate_children`](Self::animate_children)'s job. Reduced motion
    /// lands every size at once. Applies to both the main tree and overlay
    /// content.
    ///
    /// Direct manipulation is tracked, not chased. A size the window's own
    /// resize changes lands at once; leave the transition off while the user
    /// drags a size directly (a divider, a resize handle), so the edge stays
    /// under the pointer.
    pub fn animate_size(mut self) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Ambient,
            axes: super::child_animation::SizeAxes::BOTH,
        });
        self
    }

    /// As [`animate_size`](Self::animate_size), on a spring of its own.
    pub fn size_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Spring(transition),
            axes: super::child_animation::SizeAxes::BOTH,
        });
        self
    }

    /// As [`animate_size`](Self::animate_size), springing height only while
    /// width tracks layout changes (e.g. a split-view divider drag) at once.
    pub fn animate_height(mut self) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Ambient,
            axes: super::child_animation::SizeAxes::HEIGHT,
        });
        self
    }

    /// As [`animate_height`](Self::animate_height), on a spring of its own.
    pub fn height_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Spring(transition),
            axes: super::child_animation::SizeAxes::HEIGHT,
        });
        self
    }

    /// As [`animate_size`](Self::animate_size), springing width only while
    /// height tracks layout changes at once.
    pub fn animate_width(mut self) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Ambient,
            axes: super::child_animation::SizeAxes::WIDTH,
        });
        self
    }

    /// As [`animate_width`](Self::animate_width), on a spring of its own.
    pub fn width_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().size_transition = Some(SizeTransition {
            kind: super::child_animation::SizeSpringKind::Spring(transition),
            axes: super::child_animation::SizeAxes::WIDTH,
        });
        self
    }

    /// The spring and axes this view's size moves on, if it opted in, with
    /// `ambient` standing in for the motion profile.
    pub(crate) fn size_spring(
        &self,
        ambient: Transition,
    ) -> Option<(Transition, super::child_animation::SizeAxes)> {
        let st = self.presence.as_ref()?.size_transition?;
        let transition = match st.kind {
            super::child_animation::SizeSpringKind::Ambient => ambient,
            super::child_animation::SizeSpringKind::Spring(transition) => transition,
        };
        Some((transition, st.axes))
    }

    /// Springs this view's base visual style across rebuilds on the ambient
    /// motion profile.
    ///
    /// When a keyed view rebuilds with a different base background, border,
    /// gradient, shadow, opacity, blur, transform, corner radius, outline, or
    /// text color, the engine blends from the previously displayed visual style
    /// to the new one instead of snapping. Interactive state overrides
    /// ([`hover_style`](Self::hover_style), [`pressed_style`](Self::pressed_style),
    /// [`focused_style`](Self::focused_style), [`selected_style`](Self::selected_style))
    /// continue to layer on top cleanly.
    ///
    /// Requires a stable [`key`](Self::key). The first frame renders at rest,
    /// reduced motion snaps immediately, and layout dimensions remain governed
    /// by [`animate_size`](Self::animate_size).
    pub fn animate_style_changes(mut self) -> Self {
        self.presence_mut().style_transition =
            Some(super::child_animation::SizeSpringKind::Ambient);
        self
    }

    /// As [`animate_style_changes`](Self::animate_style_changes), on an
    /// explicit spring transition.
    pub fn style_transition(mut self, transition: Transition) -> Self {
        self.presence_mut().style_transition =
            Some(super::child_animation::SizeSpringKind::Spring(transition));
        self
    }

    /// The spring this view's cross-rebuild base-style changes move on, if it
    /// opted in, with `ambient` standing in for the motion profile.
    pub(crate) fn style_transition_spring(&self, ambient: Transition) -> Option<Transition> {
        let kind = self.presence.as_ref()?.style_transition?;
        Some(match kind {
            super::child_animation::SizeSpringKind::Ambient => ambient,
            super::child_animation::SizeSpringKind::Spring(transition) => transition,
        })
    }

    /// The container child-animation spec, if this view opted in via
    /// [`animate_children`](Self::animate_children).
    pub(crate) fn child_animation(&self) -> Option<&ChildAnimation> {
        self.presence
            .as_ref()
            .and_then(|p| p.child_animation.as_ref())
    }

    /// This child's enter-transition override, if any.
    pub(crate) fn transition_in_override(&self) -> Option<&ViewTransition> {
        self.presence
            .as_ref()
            .and_then(|p| p.transition_in.as_ref())
    }

    /// This child's exit-transition override, if any.
    pub(crate) fn transition_out_override(&self) -> Option<&ViewTransition> {
        self.presence
            .as_ref()
            .and_then(|p| p.transition_out.as_ref())
    }

    /// This child's FLIP override, if any.
    pub(crate) fn animate_layout_override(&self) -> Option<bool> {
        self.presence.as_ref().and_then(|p| p.animate_layout)
    }

    /// Shows a foreign texture — content another renderer draws — as this
    /// view's image, stretched to its layout box.
    ///
    /// It is drawn like [`image`](Self::image): clipped, rounded, faded and
    /// ordered with everything around it. Unlike an image, its pixels change
    /// whenever its producer renders, so no content cache holds this view.
    /// Size the texture to the box's physical pixels for a 1:1 copy. Like
    /// `image`, a later [`style`](Self::style) call replaces it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let viewport = renderer.register_foreign_texture(engine_view)?;
    /// View::new()
    ///     .foreign_texture(viewport)
    ///     .flex(1.0)
    /// ```
    #[inline]
    pub fn foreign_texture(mut self, id: ForeignTextureId) -> Self {
        self.style = self
            .style
            .texture(id.texture(), 1.0)
            .image_fit(crate::api::ImageFit::Fill);
        self.foreign_texture_id = Some(id);
        self.gpu_canvas = None;
        self
    }

    /// Clears all mutually exclusive view-carried media sources (`gpu_canvas`,
    /// `svg_image`, `raster_image`).
    fn clear_media_sources(&mut self) {
        self.gpu_canvas = None;
        #[cfg(feature = "svg")]
        {
            self.svg_image = None;
        }
        #[cfg(feature = "raster-images")]
        {
            self.raster_image = None;
        }
    }

    /// Whether this view carries a monochrome template SVG source.
    pub(crate) fn is_svg_template(&self) -> bool {
        #[cfg(feature = "svg")]
        {
            self.svg_image.as_ref().is_some_and(|s| s.template)
        }
        #[cfg(not(feature = "svg"))]
        {
            false
        }
    }

    /// Renders custom `wgpu` content directly into a layout-managed backing
    /// texture sized to this view's physical box.
    ///
    /// Unlike [`foreign_texture`](Self::foreign_texture), Lumina owns the
    /// texture's lifecycle: the post-layout resolve pass
    /// (`Renderer::resolve_images` / `HeadlessContext::resolve_images`)
    /// allocates and resizes the texture as layout or DPI changes, the frame
    /// invokes `canvas`'s painter before compositing, and the texture is freed
    /// once no view shows `canvas`.
    ///
    /// A view shows one primary texture source: this replaces any
    /// [`foreign_texture`](Self::foreign_texture), `svg_image`,
    /// or `raster_image`. Like [`foreign_texture`](Self::foreign_texture),
    /// content caches never freeze a GPU canvas.
    #[inline]
    pub fn gpu_canvas(mut self, canvas: GpuCanvas) -> Self {
        self.style.effects_mut().image_fit = crate::api::ImageFit::Fill;
        self.clear_media_sources();
        self.gpu_canvas = Some(canvas);
        self.foreign_texture_id = None;
        self
    }

    /// Sets a grunge/overlay texture.
    #[inline]
    pub fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        let fx = self.style.effects_mut();
        fx.texture = texture;
        fx.texture_mix = intensity;
        self
    }

    /// Displays an image texture as the primary content of this view.
    ///
    /// Sets the texture to full blend (1.0) so the image is the only content.
    /// Use `.image_fit()` to control aspect ratio behavior.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let icon = textures.load_svg(&device, &queue, layout,
    ///     include_bytes!("icon.svg"), 24, 24, 2.0, Some("Icon"))?;
    ///
    /// View::new()
    ///     .image(icon)
    ///     .width(24.0)
    ///     .height(24.0)
    /// ```
    #[inline]
    pub fn image(mut self, texture: TextureId) -> Self {
        let fx = self.style.effects_mut();
        fx.texture = texture;
        fx.texture_mix = 1.0;
        self
    }

    /// Displays a template image texture for icon tinting.
    ///
    /// The texture's alpha channel acts as a stencil — opaque pixels show the
    /// view's background color, transparent pixels stay transparent. Set the
    /// tint color via `background()` or `with_style(|s| s.background(color))`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Icon rasterized as white strokes on transparent background
    /// let icon = textures.load_svg(&device, &queue, layout,
    ///     include_bytes!("icon.svg"), 24, 24, 2.0, Some("Icon"))?;
    ///
    /// View::new()
    ///     .image_template(icon)
    ///     .with_style(|s| s.background(Color::RED).width(24.0).height(24.0))
    /// // Result: red icon shape on transparent background
    /// ```
    #[inline]
    pub fn image_template(mut self, texture: TextureId) -> Self {
        let fx = self.style.effects_mut();
        fx.texture = texture;
        fx.texture_mix = 1.0;
        fx.texture_is_template = true;
        self
    }

    /// Displays an SVG rasterized at this view's laid-out size.
    ///
    /// Unlike [`image`](Self::image) with a pre-rasterized texture, the SVG
    /// is rasterized after layout at the node's physical pixel size (laid-out
    /// size × DPI scale) and cached by content and size — so it is crisp at
    /// any display size instead of upscaling a fixed bake.
    ///
    /// When `template` is true the SVG is treated as a monochrome stencil
    /// (pass white-filled bytes) tinted by the view's `background` color,
    /// exactly like [`image_template`](Self::image_template).
    ///
    /// Requires the post-layout image resolve pass: `Renderer::resolve_images`
    /// in windowed apps, `HeadlessContext::resolve_images` in headless
    /// rendering. Without it the view renders no image. A view shows one
    /// image source: this replaces any [`raster_image`](Self::raster_image).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .svg_image(include_bytes!("icon.svg").as_slice(), true)
    ///     .with_style(|s| s.width(48.0).height(48.0).background(Color::RED))
    /// ```
    #[cfg(feature = "svg")]
    pub fn svg_image(mut self, data: impl Into<std::sync::Arc<[u8]>>, template: bool) -> Self {
        let data: std::sync::Arc<[u8]> = data.into();
        self.clear_media_sources();
        self.svg_image = Some(Box::new(SvgImageSource {
            hash: content_hash(&data),
            data,
            template,
        }));
        self
    }

    /// Displays an encoded raster image (PNG, JPEG, WebP, GIF, BMP, TIFF, ...).
    ///
    /// Unlike [`image`](Self::image), which needs a [`TextureId`] minted by
    /// the renderer, the view carries the bytes and the engine owns the
    /// texture: the image resolve pass decodes and uploads them once, cached
    /// by content and size, so rebuilding a view with the same bytes never
    /// re-decodes. The texture carries mipmaps and is placed by `image_fit`,
    /// so a photo far larger than its box renders without shimmer.
    ///
    /// The decode is sized to the laid-out box, rounded up to a coarse ladder
    /// — 256, 512, 1024, 2048, native, by longest edge — so a 12 MP photo in a
    /// thumbnail grid costs a thumbnail's memory, and growing the box a little
    /// does not decode it again. EXIF orientation is applied, so a photo shot
    /// in portrait renders upright.
    ///
    /// Requires the post-layout image resolve pass: `Renderer::resolve_images`
    /// in windowed apps, `HeadlessContext::resolve_images` in headless
    /// rendering. Without it the view renders no image. Bytes that fail to
    /// decode are logged and the view renders only its background. A view
    /// shows one image source: this replaces any `svg_image` (requires the `svg` feature),
    /// and the resolved texture overwrites one set by [`image`](Self::image).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .raster_image(std::fs::read("photo.jpg")?)
    ///     .image_fit(ImageFit::Cover)
    ///     .with_style(|s| s.width(400.0).height(300.0))
    /// ```
    #[cfg(feature = "raster-images")]
    pub fn raster_image(mut self, data: impl Into<std::sync::Arc<[u8]>>) -> Self {
        let data: std::sync::Arc<[u8]> = data.into();
        self.clear_media_sources();
        self.raster_image = Some(RasterImageSource {
            hash: content_hash(&data),
            data,
        });
        self
    }

    /// Controls whether an animated [`raster_image`](Self::raster_image)
    /// (GIF, APNG, animated WebP) plays or stays paused (default: `true`).
    ///
    /// Has no effect on static images. Under `prefers-reduced-motion`, animated
    /// raster images automatically pause on frame 0 regardless of this setting.
    #[cfg(feature = "raster-images")]
    #[inline]
    pub fn image_playing(mut self, playing: bool) -> Self {
        self.raster_image_playing = playing;
        self
    }

    /// Overrides the container repeat mode of an animated
    /// [`raster_image`](Self::raster_image) (GIF, APNG, animated WebP).
    ///
    /// When omitted, the container's embedded loop count is honored (e.g.
    /// infinite loop or finite play count).
    #[cfg(feature = "raster-images")]
    #[inline]
    pub fn image_loop_mode(mut self, mode: crate::backend::textures::LoopMode) -> Self {
        self.raster_image_loop_mode = Some(mode);
        self
    }

    /// Sets how an image texture maps to this view's layout box.
    ///
    /// Only relevant when a texture is applied (via `.image()` or `.grunge_texture()`).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::ImageFit;
    ///
    /// View::new()
    ///     .image(photo_texture)
    ///     .image_fit(ImageFit::Contain)
    ///     .width(200.0)
    ///     .height(150.0)
    /// ```
    #[inline]
    pub fn image_fit(mut self, fit: crate::api::ImageFit) -> Self {
        self.style.effects_mut().image_fit = fit;
        self
    }

    /// Sets SDF distortion for wobbly edges.
    #[inline]
    pub fn distortion(mut self, strength: f32) -> Self {
        self.style.effects_mut().distortion = strength;
        self
    }

    /// Clips children to the specified shape using GPU stencil operations.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Circular avatar with clipped image
    /// View::new()
    ///     .clip_shape(Shape::Ellipse)
    ///     .size(96.0, 96.0)
    ///     .child(avatar_image)
    /// ```
    #[inline]
    pub fn clip_shape(mut self, shape: Shape) -> Self {
        self.style.effects_mut().clip_shape = Some(shape);
        self
    }

    /// Sets an alpha mask shape for feathered/gradient clipping of children.
    ///
    /// Children fade at the mask boundary instead of being sharply cut.
    /// Use `.alpha_mask_feather(px)` to control edge softness (default 1.0px).
    ///
    /// For hard-edge clipping, prefer [`clip_shape`](Self::clip_shape) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .alpha_mask(Shape::Ellipse)
    ///     .alpha_mask_feather(12.0)
    ///     .size(200.0, 200.0)
    ///     .child(content)
    /// ```
    #[inline]
    pub fn alpha_mask(mut self, shape: Shape) -> Self {
        self.style.effects_mut().alpha_mask = Some(shape);
        self
    }

    /// Sets the feather width for the alpha mask edge in logical pixels.
    ///
    /// Default is 1.0 (anti-aliased edge). Higher values create softer fades.
    #[inline]
    pub fn alpha_mask_feather(mut self, pixels: f32) -> Self {
        self.style.effects_mut().alpha_mask_feather = pixels;
        self
    }

    /// Sets a texture-based alpha mask with default settings
    /// ([`MaskFit::Fill`](crate::api::MaskFit::Fill),
    /// [`MaskMode::Alpha`](crate::api::MaskMode::Alpha), sharp edges).
    ///
    /// Masks this view and its entire subtree (backgrounds, images, gradients,
    /// backdrop blur, text, and child views) using `texture`'s alpha channel.
    /// For full control over fit, offset, inversion, luminance mode, or blur,
    /// see [`texture_mask_config`](Self::texture_mask_config).
    #[inline]
    pub fn texture_mask(mut self, texture: TextureId) -> Self {
        #[cfg(feature = "raster-images")]
        {
            self.raster_mask_image = None;
        }
        self.style.effects_mut().texture_mask = Some(crate::api::TextureMaskConfig::new(texture));
        self
    }

    /// Sets a texture-based alpha or luminance mask with full configuration.
    #[inline]
    pub fn texture_mask_config(mut self, config: crate::api::TextureMaskConfig) -> Self {
        #[cfg(feature = "raster-images")]
        {
            self.raster_mask_image = None;
        }
        self.style.effects_mut().texture_mask = Some(config);
        self
    }

    /// Masks this view and its entire subtree with an encoded raster image
    /// (PNG, WebP, GIF, JPEG, etc.) decoded and cached automatically by the
    /// engine's post-layout image resolve pass.
    ///
    /// Uses default mask settings ([`MaskFit::Fill`](crate::api::MaskFit::Fill),
    /// [`MaskMode::Alpha`](crate::api::MaskMode::Alpha)). For luminance mode,
    /// inversion, offset, fit mode, or soft blur, use
    /// [`texture_mask_image_config`](Self::texture_mask_image_config).
    #[cfg(feature = "raster-images")]
    #[inline]
    pub fn texture_mask_image(self, data: impl Into<std::sync::Arc<[u8]>>) -> Self {
        self.texture_mask_image_config(data, crate::api::TextureMaskConfig::default())
    }

    /// Masks this view and its entire subtree with an encoded raster image
    /// (PNG, WebP, GIF, JPEG, etc.) using `config`'s fit, mode, offset, invert,
    /// and blur settings.
    ///
    /// `config.texture` is populated automatically by the post-layout image
    /// resolve pass; any pre-existing `config.texture` value is replaced once
    /// the image finishes decoding.
    #[cfg(feature = "raster-images")]
    #[inline]
    pub fn texture_mask_image_config(
        mut self,
        data: impl Into<std::sync::Arc<[u8]>>,
        mut config: crate::api::TextureMaskConfig,
    ) -> Self {
        let data: std::sync::Arc<[u8]> = data.into();
        self.raster_mask_image = Some(Box::new(RasterImageSource {
            hash: content_hash(&data),
            data,
        }));
        config.texture = TextureId::NONE;
        self.style.effects_mut().texture_mask = Some(config);
        self
    }

    /// Masks this view and its entire subtree using another [`View`]'s rendered
    /// output (alpha channel).
    ///
    /// The mask view is laid out into this view's local bounding box
    /// (`0..width × 0..height`), rendered into an offscreen mask surface, and
    /// applied to this view and all of its descendants (backgrounds, gradients,
    /// images, borders, backdrop blur, text, and child views). The mask view is
    /// purely visual — it never affects layout of siblings and never receives
    /// pointer, keyboard, focus, or accessibility events.
    ///
    /// For luminance mode, inversion, blur softness, or offset, use
    /// [`mask_with`](Self::mask_with).
    #[inline]
    pub fn mask(self, mask_view: View) -> Self {
        self.mask_with(mask_view, crate::api::ViewMaskConfig::new())
    }

    /// Masks this view and its entire subtree using another [`View`]'s rendered
    /// output with custom [`ViewMaskConfig`](crate::api::ViewMaskConfig)
    /// (alpha/luminance mode, inversion, blur softness, and offset).
    #[inline]
    pub fn mask_with(mut self, mask_view: View, config: crate::api::ViewMaskConfig) -> Self {
        self.view_mask = Some(Box::new(crate::api::ViewMask::new(mask_view, config)));
        self
    }

    /// Returns the unmounted mask [`View`] attached via [`mask`](Self::mask) or
    /// [`mask_with`](Self::mask_with), if present.
    ///
    /// Once mounted into a [`ViewTree`](crate::layout::ViewTree), the mask
    /// subtree is owned by the tree's companion mask layout map (see
    /// [`ViewTree::mask_view_of`](crate::layout::ViewTree::mask_view_of)).
    #[inline]
    pub fn mask_view(&self) -> Option<&View> {
        self.view_mask.as_deref().and_then(|m| m.view.as_ref())
    }

    /// Returns the [`ViewMaskConfig`](crate::api::ViewMaskConfig) attached via
    /// [`mask`](Self::mask) or [`mask_with`](Self::mask_with), if any.
    #[inline]
    pub fn mask_config(&self) -> Option<&crate::api::ViewMaskConfig> {
        self.view_mask.as_deref().map(|m| &m.config)
    }

    /// Marks this view as containing HDR content.
    ///
    /// The compositor will preserve values > 1.0 and apply tone mapping
    /// at the final output stage rather than clamping.
    #[inline]
    pub fn hdr_content(mut self, enabled: bool) -> Self {
        self.style.effects_mut().hdr_content = enabled;
        self
    }

    /// Per-view exposure adjustment in EV stops, applied as a pre-multiply
    /// before the global tone-map pass. 0.0 = no change.
    ///
    /// This is a creative offset — the global `HdrConfig::exposure_ev` sets
    /// the baseline, and this shifts relative to it.
    #[inline]
    pub fn exposure(mut self, ev: f32) -> Self {
        self.style.effects_mut().exposure = ev;
        self
    }

    /// Enables a Material Design-style ripple effect on pointer interaction.
    ///
    /// The ripple originates from the click/touch point and expands to fill
    /// the view's bounds. Color is typically `theme.text.with_alpha(0.12)`.
    #[inline]
    pub fn ripple(mut self, color: Color) -> Self {
        self.style.effects_mut().ripple_color = Some(color);
        self
    }

    /// Enables a Windows Fluent-style reveal highlight on hover.
    ///
    /// A soft radial gradient follows the pointer position continuously,
    /// creating interactive, touch-responsive surfaces.
    /// Color is typically `theme.text.with_alpha(0.08)`.
    #[inline]
    pub fn reveal_highlight(mut self, color: Color) -> Self {
        self.style.effects_mut().reveal_color = Some(color);
        self
    }

    /// Adds a child view.
    #[inline]
    pub fn child(mut self, child: View) -> Self {
        self.children.push(child);
        self
    }

    /// Adds multiple child views.
    #[inline]
    pub fn children(mut self, children: impl IntoIterator<Item = View>) -> Self {
        self.children.extend(children);
        self
    }

    /// Builds keyed children from a collection.
    ///
    /// Each item produces a keyed child view, and a rebuild matches children by
    /// key, so an item keeps its layout node when the collection reorders. The
    /// key extractor returns any `Display` type — `u64`, `String`, `Uuid`, etc.
    /// Keys are prefixed with `"fe-"` internally to namespace them.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .flex_direction(FlexDirection::Column)
    ///     .gap(Space::Md)
    ///     .for_each(&state.messages, |msg| msg.id, |msg| {
    ///         message_bubble(msg)
    ///     })
    /// ```
    pub fn for_each<T, K, F>(mut self, items: &[T], key_fn: impl Fn(&T) -> K, view_fn: F) -> Self
    where
        K: std::fmt::Display,
        F: Fn(&T) -> View,
    {
        self.children = items
            .iter()
            .map(|item| {
                let key = format!("fe-{}", key_fn(item));
                view_fn(item).key(key)
            })
            .collect();
        self
    }

    /// Builds keyed children by repeating a template N times.
    ///
    /// Children are keyed as `"fc-0"`, `"fc-1"`, etc.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .for_count(5, |index| {
    ///         placeholder_card(index)
    ///     })
    /// ```
    pub fn for_count(mut self, count: usize, view_fn: impl Fn(usize) -> View) -> Self {
        self.children = (0..count)
            .map(|i| {
                let key = format!("fc-{i}");
                view_fn(i).key(key)
            })
            .collect();
        self
    }

    /// Returns the view's unique ID.
    #[inline]
    pub fn id(&self) -> ViewId {
        self.id
    }

    /// Returns a reference to the child views.
    #[inline]
    pub fn child_views(&self) -> &[View] {
        &self.children
    }

    /// Returns a reference to this view's [`Style`].
    #[inline]
    pub fn get_style(&self) -> &Style {
        &self.style
    }

    /// Sets a stable key for this view.
    ///
    /// Keys provide stable identity across tree rebuilds. Unlike [`ViewId`],
    /// which changes every time a view is created, keys are user-defined and
    /// persist across rebuilds.
    ///
    /// # Use Cases
    ///
    /// - **State preservation**: ViewTree transfers hover/focus/pressed state
    ///   to the new view with the same key after `set_root()`
    /// - **External references**: Libraries can maintain `HashMap<Key, Data>`
    ///   that remains valid across rebuilds
    /// - **Direct lookup**: Use `ViewTree::view_by_key()` for O(1) access
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Static key (recommended for most cases)
    /// View::new()
    ///     .key("settings-modal-trigger")
    ///     .on_click(|| {})
    ///
    /// // Dynamic key (for lists)
    /// View::new()
    ///     .key(format!("item-{}", item.id))
    ///     .text(&item.name)
    /// ```
    #[inline]
    pub fn key(mut self, key: impl Into<Cow<'static, str>>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Returns the view's stable key, if set.
    #[inline]
    pub fn get_key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Tags this view as a shared element for hero morphs.
    ///
    /// Views carrying the same id in the old and new tree of an armed rebuild
    /// ([`ViewTree::begin_shared_transition`](crate::layout::ViewTree::begin_shared_transition)
    /// then `set_root`), or in the outgoing and incoming screens of a screen
    /// transition, morph from one laid-out geometry to the other.
    ///
    /// A transition id must be unique within its tree; a duplicated id is
    /// skipped for that rebuild (logged, never guessed). An id present in
    /// only one tree does not morph — the element enters or exits through
    /// whatever presence animation its container declares.
    ///
    /// If the view has no [`key`](Self::key), the id becomes its key: shared
    /// elements ride the engine's one identity system (the scene-fragment
    /// cache, interaction state, and node transforms are all key-addressed).
    /// With the id doubling as the key on both sides, key-addressed state
    /// (scroll offsets, interaction springs) carries from the old element to
    /// the new — the standing key-continuity contract. Give the two views
    /// distinct explicit keys to share only the transition id.
    #[inline]
    pub fn transition_id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        let id = id.into();
        if self.key.is_none() {
            self.key = Some(id.clone());
        }
        self.transition_id = Some(id);
        self
    }

    /// Returns the view's shared-element transition id, if set.
    #[inline]
    pub fn get_transition_id(&self) -> Option<&str> {
        self.transition_id.as_deref()
    }

    /// Chooses how this endpoint's content behaves during a hero morph
    /// ([`TransitionContent`]). Only meaningful on a view that also carries a
    /// [`transition_id`](Self::transition_id). Defaults to
    /// [`CrossFade`](TransitionContent::CrossFade); pass
    /// [`Relayout`](TransitionContent::Relayout) to reflow the subtree at the
    /// interpolated box each frame (text-heavy heroes whose line count changes
    /// between endpoints). The two endpoints of one morph may differ — a
    /// relaid destination cross-fades against a frozen source.
    #[inline]
    pub fn transition_content(mut self, content: TransitionContent) -> Self {
        self.transition_content = content;
        self
    }

    /// Returns how this view's content morphs (defaults to
    /// [`CrossFade`](TransitionContent::CrossFade)).
    #[inline]
    pub fn get_transition_content(&self) -> TransitionContent {
        self.transition_content
    }

    /// A render- and layout-faithful deep copy that drops everything
    /// interactive.
    ///
    /// [`View`] is not [`Clone`] — its event handlers are boxed closures and
    /// its `user_data` is `Box<dyn Any>`, neither cloneable. This copies the
    /// fields that determine *layout and appearance* (style, text, children,
    /// animation, images, a11y, focus/keying) and drops the fields that carry
    /// *behaviour and identity into a live tree* (handlers, interactive style
    /// overrides, drag/pan configs, user-data registrations, the explicit
    /// hit-test opt-in). Each copied node gets a fresh [`id`](Self::id).
    ///
    /// This is exactly the shape a shared-element relayout scratch subtree
    /// needs: a standalone tree that lays out and renders identically to the
    /// destination hero but cannot leak interaction state or component
    /// registrations back into the live tree, because it carries none. The
    /// scratch tree is the isolation boundary — nothing to namespace away.
    pub(crate) fn clone_structural(&self) -> View {
        let mut view = View::new();
        view.key = self.key.clone();
        view.transition_id = self.transition_id.clone();
        view.transition_content = self.transition_content;
        view.style = self.style.clone();
        view.text_content = self.text_content.clone();
        view.a11y = self.a11y.clone();
        view.tab_index = self.tab_index;
        view.focus_group = self.focus_group.clone();
        view.focusable = self.focusable;
        view.ime_content = self.ime_content;
        view.animation = self.animation.clone();
        view.foreign_texture_id = self.foreign_texture_id;
        view.gpu_canvas = self.gpu_canvas.clone();
        #[cfg(feature = "svg")]
        {
            view.svg_image = self.svg_image.clone();
        }
        #[cfg(feature = "raster-images")]
        {
            view.raster_image = self.raster_image.clone();
            view.raster_image_playing = self.raster_image_playing;
            view.raster_image_loop_mode = self.raster_image_loop_mode;
            view.raster_mask_image = self.raster_mask_image.clone();
        }
        view.presence = self.presence.clone();
        view.children = self.children.iter().map(View::clone_structural).collect();
        view
    }

    /// Returns true if this view should be tracked for interactive states.
    ///
    /// A view is interactive if it has:
    /// - Interactive styles (hover_style, pressed_style, etc.), OR
    /// - Event handlers or drag configuration, OR
    /// - User data (e.g., tooltip/dropdown registrations that need hover tracking), OR
    /// - An explicit [`hit_testable`](Self::hit_testable) opt-in, OR
    /// - The [`interaction_group`](Self::interaction_group) mark, whose hover
    ///   its followers read.
    ///
    /// This decides hover tracking: a label inside a button hovers the button.
    /// It does not decide where a press or a click goes — those walk from the
    /// view under the pointer up to the one that handles them, so a view that
    /// is interactive only for hover never takes a click from its row.
    #[inline]
    pub fn is_interactive(&self) -> bool {
        self.interactive.is_some()
            || self.handlers.is_some()
            || self.user_data.is_some()
            || self.drag.is_some()
            || self.pan.is_some()
            || self.hit_testable
            || self.interaction_group
    }

    /// Marks this view as a hit-test target for the app's own interaction logic,
    /// without attaching any interactive style, handler, user data, or drag.
    ///
    /// A view participates in hit-test bubbling (so the hit-test layer's
    /// `interactive_key_at` can resolve to its key) only when
    /// [`is_interactive`](Self::is_interactive) is true.
    /// Use this when a keyed view drives its own interaction — e.g. a ripple
    /// surface fed through [`InteractionContext`](crate::layout::InteractionContext)
    /// — instead of the no-op `hover_style(StyleOverride::new())` that would
    /// otherwise be needed to flip that flag.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new().key("card").hit_testable() // clicks here resolve to "card"
    /// ```
    #[inline]
    pub fn hit_testable(mut self) -> Self {
        self.hit_testable = true;
        self
    }

    /// Drives this view's style from scroll position instead of time.
    ///
    /// The tree evaluates the timeline once per frame after layout and
    /// interpolates the view's [`scroll_keyframes`](Self::scroll_keyframes)
    /// by the result; no rebuild runs while the page scrolls. The progress
    /// is also readable through
    /// [`InteractionContext::scroll_progress`](crate::layout::InteractionContext::scroll_progress)
    /// by this view's key, for chrome such as a dot navigation that mirrors
    /// page progress.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // A hero that recedes and blurs over the first quarter of the page.
    /// View::new()
    ///     .raster_image(hero)
    ///     .scroll_timeline(ScrollTimeline::scroll().source(ScrollSource::Root).range(0.0, 0.25))
    ///     .scroll_style(StyleOverride::new().subtree_scale(0.85))
    /// ```
    pub fn scroll_timeline(mut self, timeline: ScrollTimeline) -> Self {
        self.scroll_timeline = Some(Box::new(timeline));
        self
    }

    /// Style stops interpolated by this view's scroll progress; see
    /// [`ScrollKeyframes`] for the interpolation rule. Without a
    /// [`scroll_timeline`](Self::scroll_timeline) the stops follow the nearest
    /// scroll ancestor's vertical progress.
    pub fn scroll_keyframes(
        mut self,
        frames: impl IntoIterator<Item = (f32, StyleOverride)>,
    ) -> Self {
        self.scroll_keyframes = Some(Box::new(ScrollKeyframes::new(frames)));
        self
    }

    /// Two-stop sugar for [`scroll_keyframes`](Self::scroll_keyframes): the
    /// built style at progress 0, `at_end` at progress 1.
    pub fn scroll_style(mut self, at_end: StyleOverride) -> Self {
        self.scroll_keyframes = Some(Box::new(ScrollKeyframes::to(at_end)));
        self
    }

    /// True when the tree must evaluate scroll progress for this view.
    #[inline]
    pub(crate) fn has_scroll_timeline(&self) -> bool {
        self.scroll_timeline.is_some() || self.scroll_keyframes.is_some()
    }

    /// Returns true if this view has a scroll handler.
    ///
    /// This is used for scroll event bubbling - when a scroll event lands on
    /// a child view, it bubbles up to the nearest scrollable ancestor.
    #[inline]
    pub fn has_scroll_handler(&self) -> bool {
        self.handlers
            .as_ref()
            .is_some_and(|h| h.on_scroll.is_some())
    }

    /// Returns true if this view has a magnify (pinch-to-zoom) handler.
    ///
    /// This is used for magnify event bubbling - when a pinch gesture lands on
    /// a child view, it bubbles up to the nearest ancestor with a magnify handler.
    #[inline]
    pub fn has_magnify_handler(&self) -> bool {
        self.handlers
            .as_ref()
            .is_some_and(|h| h.on_magnify.is_some())
    }
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}

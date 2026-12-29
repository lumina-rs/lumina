//! Overlay layer system for modals, tooltips, and dropdowns.
//!
//! This module provides types for rendering overlay content above the main ViewTree.
//! Overlays are discovered automatically during layout via [`OverlayResolver`] and
//! rendered with optional backdrop effects.
//!
//! # Architecture
//!
//! - [`Backdrop`]: Visual effect (dim/blur) behind an overlay
//! - [`OverlayLayer`]: A layer containing a ViewTree with backdrop and interaction behavior
//! - [`OverlayResolver`]: Trait for discovering overlay registrations and creating layers
//!
//! # Usage
//!
//! Lumina defines these types; lumina-ui implements `OverlayResolver` to discover
//! Modal/Tooltip/Dropdown registrations and create layers automatically.
//!
//! ```ignore
//! // One-time setup
//! tree.set_overlay_resolver(Some(Box::new(lumina_ui::StandardResolver)));
//!
//! // Overlays are now managed automatically during layout
//! tree.compute_layout_with_text(w, h, &mut measurer)?;
//! ```

use std::time::Duration;

use crate::api::{Color, Transition, ViewTransition};
use crate::math::Spring1D;

use super::layer_transform::LayerTransform;
use super::screen_transition::ScreenTransitionResolution;
use super::text_measurer::TextMeasurer;
use super::types::Rect;
use super::view_tree::ViewTree;

/// Backdrop effect rendered behind an overlay.
///
/// Backdrops provide visual separation between overlay content and the
/// content beneath. Common effects include dimming (semi-transparent color)
/// and blur.
///
/// # Examples
///
/// ```
/// use lumina::layout::Backdrop;
///
/// // Modal with dim background
/// let dim = Backdrop::dim(0.5);
///
/// // Translucent backdrop blur
/// let blur = Backdrop::blur(20.0);
///
/// // Combined dim and blur
/// let combined = Backdrop::dim_blur(0.3, 16.0);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    /// Semi-transparent color overlay.
    ///
    /// `None` means no color overlay (just blur, if any).
    pub color: Option<Color>,

    /// Blur radius in logical pixels.
    ///
    /// `0.0` means no blur.
    pub blur_radius: f32,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self {
            color: None,
            blur_radius: 0.0,
        }
    }
}

impl Backdrop {
    /// Creates a backdrop with a semi-transparent dim effect.
    ///
    /// # Arguments
    ///
    /// * `opacity` - Opacity of the black overlay (0.0 = transparent, 1.0 = opaque black)
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::layout::Backdrop;
    ///
    /// let dim = Backdrop::dim(0.5); // 50% black overlay
    /// ```
    pub fn dim(opacity: f32) -> Self {
        Self {
            color: Some(Color::linear(0.0, 0.0, 0.0, opacity)),
            blur_radius: 0.0,
        }
    }

    /// Creates a backdrop with blur effect only.
    ///
    /// # Arguments
    ///
    /// * `radius` - Blur radius in logical pixels
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::layout::Backdrop;
    ///
    /// let blur = Backdrop::blur(20.0); // 20px blur
    /// ```
    pub fn blur(radius: f32) -> Self {
        Self {
            color: None,
            blur_radius: radius,
        }
    }

    /// Creates a backdrop with both dim and blur effects.
    ///
    /// # Arguments
    ///
    /// * `opacity` - Opacity of the black overlay
    /// * `radius` - Blur radius in logical pixels
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::layout::Backdrop;
    ///
    /// let backdrop = Backdrop::dim_blur(0.3, 16.0);
    /// ```
    pub fn dim_blur(opacity: f32, radius: f32) -> Self {
        Self {
            color: Some(Color::linear(0.0, 0.0, 0.0, opacity)),
            blur_radius: radius,
        }
    }

    /// Creates a backdrop with a custom color.
    ///
    /// # Arguments
    ///
    /// * `color` - The color to overlay
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::{Color, layout::Backdrop};
    ///
    /// let backdrop = Backdrop::color(Color::linear(0.0, 0.0, 0.5, 0.3)); // Blue tint
    /// ```
    pub fn color(color: Color) -> Self {
        Self {
            color: Some(color),
            blur_radius: 0.0,
        }
    }

    /// Returns true if this backdrop has no visual effect.
    pub fn is_empty(&self) -> bool {
        self.color.is_none() && self.blur_radius <= 0.0
    }
}

/// How the keyboard reaches the views of an [`OverlayLayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum OverlayFocus {
    /// Every key goes to this layer alone: Tab stays within it, and nothing
    /// beneath it can be reached from the keyboard. A modal.
    Trapped,
    /// The layer's focusable views are stops in the Tab order of the tree
    /// the layer lies over. They come where the view that registered the
    /// layer sits in that tree (the view whose key is the layer's
    /// [`key`](OverlayLayer::key)), and last when no view has that key. A
    /// focused view in the layer receives keys as one in the tree does. A
    /// stack of toasts; a popover that is not modal.
    InTabOrder,
    /// Tab never enters the layer, and a view in it receives no key. A
    /// tooltip; a menu driven from the control that opened it.
    #[default]
    Unreachable,
}

/// A layer rendered above the main ViewTree.
///
/// Overlay layers contain their own ViewTree and can have backdrop effects,
/// pointer blocking, and focus trapping behavior.
///
/// # Lifecycle
///
/// Overlay layers are typically created by an [`OverlayResolver`] during
/// layout computation. The resolver discovers overlay registrations in the
/// main tree (via `user_data`) and creates corresponding layers.
///
/// # Example
///
/// ```ignore
/// let layer = OverlayLayer {
///     key: "confirm-dialog".to_string(),
///     tree: dialog_tree,
///     backdrop: Some(Backdrop::dim(0.5)),
///     blocks_pointer: true,
///     focus: OverlayFocus::Trapped,
/// };
/// ```
pub struct OverlayLayer {
    /// Unique identifier for updates/removal.
    ///
    /// This key is used to match overlay layers across frames and for
    /// targeted removal via [`ViewTree::remove_overlay`].
    pub key: String,

    /// The overlay's view hierarchy.
    ///
    /// This ViewTree is laid out and rendered independently of the main tree.
    pub tree: ViewTree,

    /// The available size to lay [`tree`](Self::tree) out within — the overlay's
    /// own layout box, not the window's.
    ///
    /// `None` lays the tree out at the full window viewport (the default for
    /// manually-managed overlays). Resolver-managed overlays set their anchored
    /// box — a leading drawer is `size`-wide and full-height; a sheet is
    /// full-width and `detent`-tall — so width/height-percent content fills that
    /// box instead of stretching to the whole window on every relayout.
    pub layout_size: Option<(f32, f32)>,

    /// Backdrop effect rendered behind this overlay.
    ///
    /// `None` means no backdrop (overlay floats above content).
    pub backdrop: Option<Backdrop>,

    /// Whether this overlay blocks pointer events to layers below.
    ///
    /// When `true`, clicking outside the overlay's content area triggers
    /// [`OverlayResolver::handle_backdrop_click`] and doesn't propagate
    /// to the main tree.
    ///
    /// Typical values:
    /// - Modal: `true` (click backdrop to dismiss)
    /// - Tooltip: `false` (pass-through)
    /// - Dropdown: `true` (click outside to close)
    pub blocks_pointer: bool,

    /// How the keyboard reaches this overlay's views.
    pub focus: OverlayFocus,

    /// Whether pointer/scroll/magnify routing hit-tests this overlay's actual
    /// views instead of its bounding box.
    ///
    /// By default an overlay consumes every event inside its tree's root
    /// bounds. A layer laid out at the full viewport but only sparsely
    /// occupied — a corner toast stack, a floating indicator with interactive
    /// bits — would swallow all input that way. With this set, an event is
    /// routed to the overlay only where [`ViewTree::node_at`] finds a view
    /// (respecting `pointer_events(false)` and per-view transforms); events
    /// over empty regions fall through to the layers and main tree below.
    ///
    /// Only meaningful with `blocks_pointer == false`; a blocking overlay
    /// consumes everything regardless.
    pub hit_test_content: bool,

    /// Z-index for ordering overlays relative to each other.
    ///
    /// Higher values render on top and receive pointer events first.
    /// Overlays with the same z_index are ordered by insertion time.
    ///
    /// Typical values:
    /// - App-level overlays (dropdowns, modals, tooltips): `0` (default)
    /// - Devtools panels (inspector, profiler): `1000`
    pub z_index: i32,

    // === Animation ===
    /// Transition for entry animation (progress 0 → 1).
    ///
    /// Default: fade only (opacity 0 → 1)
    pub entry_transition: ViewTransition,

    /// Transition for exit animation (progress 1 → 0).
    ///
    /// If `None`, uses `entry_transition` reversed.
    pub exit_transition: Option<ViewTransition>,

    /// Spring physics for animation.
    ///
    /// Controls how quickly the overlay animates in/out.
    pub(crate) animation_spring: Spring1D,

    /// Current animation progress (0.0 = hidden, 1.0 = fully visible).
    ///
    /// This is updated by [`ViewTree::update_overlay_animations`](crate::ViewTree::update_overlay_animations).
    pub animation_progress: f32,

    /// Whether this overlay is closing (animating out).
    ///
    /// When `true`, the spring animates toward 0. When animation completes,
    /// the overlay is automatically removed.
    pub is_closing: bool,

    /// Live drag state for swipe-to-dismiss; `None` outside a drag.
    ///
    /// Set fresh from the owning registration each frame while a finger is
    /// down, and deliberately NOT migrated by
    /// [`ViewTree::set_overlay`](super::ViewTree::set_overlay) — the
    /// registration's signal is the source of truth during a drag.
    pub interactive_dismiss: Option<InteractiveDismiss>,

    /// The layer this one was opened from, when its registration lives in
    /// that layer's tree rather than the main tree — a dropdown inside a
    /// modal. The child is a top-level layer like any other, but it sits
    /// directly above its parent, closes with it, and rides the parent's
    /// entry and exit transform.
    pub parent: Option<String>,
}

/// Below this settled progress a slow-released dismiss drag closes the overlay;
/// at or above it the overlay springs back open. A decisive fling overrides
/// position — see [`FLING_DECISIVE`](super::screen_transition::FLING_DECISIVE).
pub const DISMISS_THRESHOLD: f32 = 0.5;

/// Live drag state for an overlay's swipe-to-dismiss gesture.
///
/// While `released` is `None`, the finger owns the overlay:
/// [`ViewTree::update_overlay_animations`](super::ViewTree::update_overlay_animations)
/// pins [`animation_progress`](OverlayLayer::animation_progress) to `progress`
/// instead of running the spring. Setting `released` hands off to the spring —
/// toward removal or back to fully open — after which the field clears.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct InteractiveDismiss {
    /// Finger-driven progress in `[0, 1]`, in
    /// [`animation_progress`](OverlayLayer::animation_progress)'s sense:
    /// `1.0` = fully open, `0.0` = dismissed.
    pub progress: f32,
    /// Release velocity in progress-units/sec once the finger lifts (negative =
    /// toward dismiss); `None` while still dragging.
    pub released: Option<f32>,
}

impl InteractiveDismiss {
    /// Creates a new active [`InteractiveDismiss`] at the given `progress`
    /// (`1.0` = fully open, `0.0` = dismissed) with `released = None`.
    #[inline]
    pub const fn new(progress: f32) -> Self {
        Self {
            progress,
            released: None,
        }
    }

    /// Sets the release velocity in progress-units/sec (negative = toward dismiss).
    #[inline]
    pub const fn with_released(mut self, velocity: Option<f32>) -> Self {
        self.released = velocity;
        self
    }

    /// Mutates this dismiss state in place and returns it.
    #[inline]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

impl std::fmt::Debug for OverlayLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayLayer")
            .field("key", &self.key)
            .field("tree", &"<ViewTree>")
            .field("backdrop", &self.backdrop)
            .field("blocks_pointer", &self.blocks_pointer)
            .field("focus", &self.focus)
            .field("hit_test_content", &self.hit_test_content)
            .field("z_index", &self.z_index)
            .field("layout_size", &self.layout_size)
            .field("animation_progress", &self.animation_progress)
            .field("is_closing", &self.is_closing)
            .field("interactive_dismiss", &self.interactive_dismiss)
            .field("parent", &self.parent)
            .finish()
    }
}

impl OverlayLayer {
    /// Creates a new overlay layer with default settings.
    ///
    /// # Arguments
    ///
    /// * `key` - Unique identifier for this overlay
    /// * `tree` - The ViewTree containing overlay content
    ///
    /// # Default Settings
    ///
    /// - No backdrop
    /// - Does not block pointer events
    /// - Out of the keyboard's reach ([`OverlayFocus::Unreachable`])
    /// - Fade transition with smooth spring
    /// - Starts at progress=0 (hidden, will animate in)
    pub fn new(key: impl Into<String>, tree: ViewTree) -> Self {
        Self {
            key: key.into(),
            tree,
            layout_size: None,
            backdrop: None,
            blocks_pointer: false,
            focus: OverlayFocus::Unreachable,
            hit_test_content: false,
            z_index: 0,
            entry_transition: ViewTransition::default(),
            exit_transition: None,
            animation_spring: Spring1D::new(0.0)
                .configure(Transition::spring(Duration::from_millis(360), 0.0)),
            animation_progress: 0.0,
            is_closing: false,
            interactive_dismiss: None,
            parent: None,
        }
    }

    /// Marks this layer as opened from `parent`; see [`OverlayLayer::parent`].
    pub fn parent(mut self, parent: impl Into<String>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    /// Sets the z-index for overlay ordering.
    ///
    /// Higher values render on top and receive pointer events first.
    /// Use for devtools panels or other chrome that should stay above
    /// app-level overlays like dropdowns and modals.
    pub fn z_index(mut self, z: i32) -> Self {
        self.z_index = z;
        self
    }

    /// Sets the backdrop effect.
    pub fn backdrop(mut self, backdrop: Backdrop) -> Self {
        self.backdrop = Some(backdrop);
        self
    }

    /// Sets the available size to lay this overlay's [`tree`](Self::tree) out
    /// within (its own layout box), instead of the full window viewport.
    ///
    /// Resolver-managed overlays use this to keep an edge-anchored panel at its
    /// intended size — a leading drawer stays `width`-wide rather than stretching
    /// to fill the window when its content sizes with width-percent.
    pub fn layout_size(mut self, width: f32, height: f32) -> Self {
        self.layout_size = Some((width, height));
        self
    }

    /// Sets whether this overlay blocks pointer events.
    pub fn blocks_pointer(mut self, blocks: bool) -> Self {
        self.blocks_pointer = blocks;
        self
    }

    /// Sets how the keyboard reaches this overlay's views.
    pub fn focus(mut self, focus: OverlayFocus) -> Self {
        self.focus = focus;
        self
    }

    /// Sets whether event routing hit-tests this overlay's views instead of
    /// its bounding box (see [`hit_test_content`](Self::hit_test_content)).
    pub fn hit_test_content(mut self, content: bool) -> Self {
        self.hit_test_content = content;
        self
    }

    /// Sets the entry transition (animation from hidden to visible).
    pub fn entry(mut self, transition: ViewTransition) -> Self {
        self.entry_transition = transition;
        self
    }

    /// Sets the exit transition (animation from visible to hidden).
    ///
    /// If not set, the entry transition is used in reverse.
    pub fn exit(mut self, transition: ViewTransition) -> Self {
        self.exit_transition = Some(transition);
        self
    }

    /// Sets the spring the entry and exit animations run on.
    pub fn spring(mut self, transition: Transition) -> Self {
        self.animation_spring.transition = transition;
        self
    }

    /// Sets initial velocity for the animation spring.
    ///
    /// This gives the spring momentum at the start, avoiding the slow
    /// acceleration phase when starting from rest. Use positive values
    /// for entry animations (moving toward target=1.0).
    ///
    /// # Arguments
    ///
    /// * `velocity` - Initial velocity (typical: 2.0-5.0 for smooth start)
    pub fn initial_velocity(mut self, velocity: f32) -> Self {
        self.animation_spring.velocity = velocity;
        self
    }

    /// Sets the initial animation progress.
    ///
    /// This makes the overlay immediately partially visible when it appears,
    /// avoiding the "fade from nothing" effect. Use values like 0.3-0.5 for
    /// overlays that should appear quickly.
    ///
    /// # Arguments
    ///
    /// * `progress` - Initial progress (0.0 = hidden, 1.0 = fully visible)
    pub fn initial_progress(mut self, progress: f32) -> Self {
        self.animation_spring.current = progress;
        self.animation_progress = progress;
        self
    }

    /// Convenience: configures as a modal with animation.
    ///
    /// - Blocks pointer, traps focus
    /// - Dim backdrop
    /// - Scale + fade transition on a 240 ms spring
    ///
    /// The spring starts already moving, so the modal responds at once
    /// instead of easing out of rest.
    pub fn as_modal(self, dim_opacity: f32) -> Self {
        self.backdrop(Backdrop::dim(dim_opacity))
            .blocks_pointer(true)
            .focus(OverlayFocus::Trapped)
            // Start at 40% opacity, 97% scale - animates to 100%/100%
            .entry(ViewTransition::modal(0.97, 0.4))
            .spring(Transition::spring(Duration::from_millis(240), 0.0))
            .initial_velocity(3.0)
    }

    /// Convenience: configures as a tooltip with animation.
    ///
    /// - Pass-through (no blocking)
    /// - No backdrop
    /// - Fade + slight offset transition with snappy spring
    pub fn as_tooltip(self) -> Self {
        self.blocks_pointer(false)
            .focus(OverlayFocus::Unreachable)
            .entry(ViewTransition::fade().with_offset(0.0, 4.0))
            .spring(Transition::spring(Duration::from_millis(310), 0.0))
    }

    /// Convenience: configures as a dropdown with animation.
    ///
    /// - Blocks pointer, traps focus
    /// - No backdrop
    /// - Fade + slide down transition
    pub fn as_dropdown(self) -> Self {
        self.blocks_pointer(true)
            .focus(OverlayFocus::Trapped)
            .entry(ViewTransition::fade().with_offset(0.0, -8.0))
            .spring(Transition::spring(Duration::from_millis(310), 0.0))
    }

    /// Returns the current transition to use based on closing state.
    pub fn current_transition(&self) -> &ViewTransition {
        if self.is_closing {
            self.exit_transition
                .as_ref()
                .unwrap_or(&self.entry_transition)
        } else {
            &self.entry_transition
        }
    }

    /// Returns true if the overlay is fully visible (animation complete).
    pub fn is_fully_visible(&self) -> bool {
        !self.is_closing && self.animation_progress >= 0.99
    }

    /// Returns true if the overlay animation is in progress.
    pub fn is_animating(&self) -> bool {
        if self.is_closing {
            self.animation_progress >= 0.001
        } else {
            self.animation_progress < 0.99
        }
    }
}

/// Each overlay layer's pose this frame, in layer order. A layer opened from
/// another ([`OverlayLayer::parent`](OverlayLayer::parent))
/// rides its parent's pose on top of its own, so a dropdown fades and slides
/// with the modal that opened it. Parents precede their children in the
/// layer list, so a parent's pose is final by the time its child composes
/// with it.
///
/// Layer `i` sits at base z `z_step * (i + 1) + 1`. A layer whose tree has no
/// laid-out bounds yet scales about the viewport.
pub fn overlay_poses(tree: &ViewTree, viewport: (f32, f32), z_step: f32) -> Vec<LayerTransform> {
    let layers: Vec<&OverlayLayer> = tree.overlays().collect();
    let mut poses: Vec<LayerTransform> = Vec::with_capacity(layers.len());
    for (i, overlay) in layers.iter().enumerate() {
        let transition = overlay.current_transition();
        let (opacity, scale, offset_x, offset_y) =
            transition.interpolate(overlay.animation_progress);
        let bounds = overlay
            .tree
            .cached_bounds()
            .unwrap_or(Rect::new(0.0, 0.0, viewport.0, viewport.1));
        let own = LayerTransform {
            scale: LayerTransform::uniform_scale(scale),
            anchor: [
                bounds.x + bounds.width * transition.scale_anchor[0],
                bounds.y + bounds.height * transition.scale_anchor[1],
            ],
            offset: [offset_x, offset_y],
            opacity,
            z_offset: z_step * (i + 1) as f32 + 1.0,
        };
        let parent = overlay
            .parent
            .as_deref()
            .and_then(|p| layers.iter().position(|l| l.key == p))
            .filter(|&pi| pi < i);
        poses.push(match parent {
            Some(pi) => own.within(&poses[pi]),
            None => own,
        });
    }
    poses
}

/// One entry produced by [`OverlayResolver::resolve_entries`].
#[derive(Debug)]
#[non_exhaustive]
pub enum ResolvedOverlay {
    /// Install or replace the overlay with a freshly built [`OverlayLayer`].
    Replace(Box<OverlayLayer>),
    /// Keep the existing live overlay with this key in place, preserving its
    /// laid-out [`ViewTree`], scene cache, and text measurements.
    Keep(String),
}

impl ResolvedOverlay {
    /// Wraps a freshly built [`OverlayLayer`] in [`Self::Replace`].
    pub fn replace(layer: OverlayLayer) -> Self {
        Self::Replace(Box::new(layer))
    }
}

/// Discovers overlay registrations and creates overlay layers.
///
/// This trait is defined by Lumina and implemented by lumina-ui. It's called
/// during [`ViewTree::compute_layout_with_text`] to discover views that register
/// overlays (via `user_data`) and create corresponding [`OverlayLayer`]s.
///
/// # Implementation Notes
///
/// Implementations should:
/// 1. Query `tree.query_user_data::<YourRegistrationType>()` to find registrations
/// 2. Check visibility conditions (e.g., `modal.visible.get()`)
/// 3. Create ViewTrees for visible overlays
/// 4. Compute layout for overlay trees
/// 5. Position overlays (center for modals, relative to anchor for tooltips)
/// 6. Return layers in back-to-front order
///
/// # Example
///
/// ```ignore
/// struct StandardResolver;
///
/// impl OverlayResolver for StandardResolver {
///     fn resolve(
///         &self,
///         tree: &ViewTree,
///         measurer: &mut dyn TextMeasurer,
///         viewport: (f32, f32),
///     ) -> Vec<OverlayLayer> {
///         let mut layers = Vec::new();
///
///         for (_, key, reg, bounds) in tree.query_user_data::<ModalRegistration>() {
///             if reg.visible.get() {
///                 let content = (reg.content)();
///                 let mut overlay = ViewTree::new(content).unwrap();
///                 overlay.compute_layout_with_text(viewport.0, viewport.1, measurer).unwrap();
///                 // ... position and configure layer ...
///                 layers.push(layer);
///             }
///         }
///
///         layers
///     }
/// }
/// ```
pub trait OverlayResolver {
    /// Discovers and creates overlay layers.
    ///
    /// Called during layout computation to discover overlay registrations
    /// and create corresponding layers.
    ///
    /// # Arguments
    ///
    /// * `tree` - The main ViewTree (for querying user_data)
    /// * `text_measurer` - For laying out overlay content
    /// * `viewport` - Available size `(width, height)` for positioning
    ///
    /// # Returns
    ///
    /// List of overlay layers to render, in back-to-front order.
    fn resolve(
        &self,
        tree: &ViewTree,
        text_measurer: &mut dyn TextMeasurer,
        viewport: (f32, f32),
    ) -> Vec<OverlayLayer>;

    /// Discovers overlay layers while allowing unchanged live layers to be
    /// kept in place via [`ResolvedOverlay::Keep`].
    ///
    /// The default implementation calls [`resolve`](Self::resolve) and wraps
    /// every returned layer in [`ResolvedOverlay::Replace`].
    fn resolve_entries(
        &self,
        tree: &ViewTree,
        text_measurer: &mut dyn TextMeasurer,
        viewport: (f32, f32),
    ) -> Vec<ResolvedOverlay> {
        self.resolve(tree, text_measurer, viewport)
            .into_iter()
            .map(ResolvedOverlay::replace)
            .collect()
    }

    /// Called when a pointer event hits a blocking overlay's backdrop.
    ///
    /// This allows implementing "click outside to dismiss" behavior.
    ///
    /// # Arguments
    ///
    /// * `tree` - The main ViewTree (for finding the registration)
    /// * `overlay_key` - The key of the overlay whose backdrop was clicked
    ///
    /// # Returns
    ///
    /// `true` if the overlay should be removed.
    ///
    /// # Default Implementation
    ///
    /// Returns `false` (don't dismiss).
    fn handle_backdrop_click(&self, _tree: &ViewTree, _overlay_key: &str) -> bool {
        false
    }

    /// Called when Escape is pressed and `overlay_key` is the topmost overlay
    /// eligible for keyboard dismissal.
    ///
    /// This is the keyboard analog of [`handle_backdrop_click`](Self::handle_backdrop_click):
    /// it lets an overlay dismiss itself when the user presses Escape, without
    /// every app hand-wiring an Escape shortcut. The engine calls this for the
    /// single topmost overlay that blocks pointer or traps focus (skipping any
    /// already animating closed), and removes that overlay if this returns `true`.
    ///
    /// # Arguments
    ///
    /// * `tree` - The main ViewTree (for finding the registration)
    /// * `overlay_key` - The key of the overlay the user is trying to dismiss
    ///
    /// # Returns
    ///
    /// `true` if the overlay should be removed (which consumes the Escape).
    ///
    /// # Default Implementation
    ///
    /// Returns `false` (don't dismiss). With no resolver wired, Escape behaves
    /// exactly as before.
    fn handle_escape(&self, _tree: &ViewTree, _overlay_key: &str) -> bool {
        false
    }

    /// Discovers or advances a screen transition for this frame.
    ///
    /// Called once per layout, after [`resolve`](Self::resolve), with the same
    /// shared `&ViewTree` (so it can read the live transition via
    /// [`ViewTree::screen_transition`] to detect completion). This is the screen
    /// analog of `resolve` — it lets a navigation stack emit a two-screen
    /// transition through the one discovery mechanism resolvers already drive,
    /// rather than introducing a second pass.
    ///
    /// Returns:
    /// - [`Begin`](ScreenTransitionResolution::Begin) to install a new
    ///   transition (replacing any in-flight one),
    /// - [`Keep`](ScreenTransitionResolution::Keep) to leave the in-flight one
    ///   untouched (spring and trees preserved),
    /// - [`Clear`](ScreenTransitionResolution::Clear) to remove it.
    ///
    /// A resolver that returns `Keep` while a transition runs must switch to
    /// `Clear` once it observes [`TransitionState::Completed`](crate::layout::TransitionState)
    /// and commits the destination — the engine never auto-clears, so the
    /// incoming screen stays live until the consumer hands off (this is what
    /// makes the swap seamless).
    ///
    /// # Default Implementation
    ///
    /// Returns [`Clear`](ScreenTransitionResolution::Clear): with no override,
    /// no resolver-driven transition is ever active. Note this *clears* the slot
    /// each layout — a resolver, once set, owns the screen-transition slot (just
    /// as it owns resolver-managed overlays), so drive transitions through this
    /// method rather than mixing a set resolver with manual
    /// [`begin_screen_transition`](ViewTree::begin_screen_transition).
    fn resolve_screen_transition(
        &self,
        _tree: &ViewTree,
        _text_measurer: &mut dyn TextMeasurer,
        _viewport: (f32, f32),
    ) -> ScreenTransitionResolution {
        ScreenTransitionResolution::Clear
    }

    /// Updates the currently hovered view, scoped to the overlay layer that
    /// received the pointer (`None` for the main tree).
    ///
    /// Called automatically by [`ViewTree`] during pointer dispatch, cursor
    /// leave, and overlay resolution/layout (both before [`resolve`](Self::resolve)
    /// so rebuilt subtrees carry fresh [`ViewId`](crate::api::ViewId)s and
    /// after overlay layout when layers open, close, or resize) using the same
    /// `blocks_pointer` and content-hit-test rules as pointer event routing:
    ///
    /// - `(None, Some(id))` — pointer is over `id` in the main tree (not
    ///   occluded by any overlay).
    /// - `(Some(key), Some(id))` — pointer is over `id` inside overlay `key`.
    /// - `(None, None)` — pointer left the window, is over empty space, is
    ///   captured by a drag, or was intercepted by a blocking overlay's
    ///   backdrop.
    fn set_hovered(&self, _overlay_key: Option<&str>, _view_id: Option<crate::api::ViewId>) {}

    /// Returns the next time the resolver needs a redraw (e.g., pending tooltip delay).
    ///
    /// The app runner can use this to schedule a `WaitUntil` wake-up so tooltip
    /// delays complete even when the cursor is stationary.
    ///
    /// `web_time::Instant` is `std::time::Instant` on native targets; on wasm
    /// it's the implementation that actually works in a browser.
    fn next_wake(&self) -> Option<web_time::Instant> {
        None
    }
}

#[cfg(test)]
#[path = "overlay_focus_tests.rs"]
mod focus_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay_tree() -> ViewTree {
        let mut tree = ViewTree::new(
            crate::api::View::new().style(crate::api::Style::new().width(100.0).height(40.0)),
        )
        .expect("overlay tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        tree
    }

    /// A menu opened from a sheet rides the sheet: while the sheet is still
    /// sliding in, the menu is carried along by the same offset and fade.
    #[test]
    fn a_child_overlay_rides_its_parents_pose() {
        let mut main = ViewTree::new(crate::api::View::new()).expect("tree");
        main.compute_layout(800.0, 600.0).expect("layout");
        let mut sheet = OverlayLayer::new("sheet", overlay_tree())
            .entry(ViewTransition::offset(100.0, 0.0).combined(&ViewTransition::fade()));
        sheet.animation_progress = 0.5;
        let mut menu = OverlayLayer::new("menu", overlay_tree()).parent("sheet");
        menu.animation_progress = 1.0;
        main.set_overlay(sheet);
        main.set_overlay(menu);

        let poses = overlay_poses(&main, (800.0, 600.0), 10.0);
        assert_eq!(poses.len(), 2);
        let (sheet, menu) = (poses[0], poses[1]);
        assert!(
            sheet.offset[0] > 0.0 && sheet.offset[0] < 100.0,
            "{sheet:?}"
        );
        assert!(sheet.opacity < 1.0, "{sheet:?}");
        assert_eq!(
            menu.offset, sheet.offset,
            "menu is identity inside the sheet"
        );
        assert_eq!(menu.opacity, sheet.opacity);
        assert_eq!(menu.z_offset, 21.0, "z stays the menu's own layer");
    }

    #[test]
    fn backdrop_dim() {
        let b = Backdrop::dim(0.5);
        assert!(b.color.is_some());
        assert_eq!(b.color.unwrap().alpha(), 0.5);
        assert_eq!(b.blur_radius, 0.0);
    }

    #[test]
    fn backdrop_blur() {
        let b = Backdrop::blur(20.0);
        assert!(b.color.is_none());
        assert_eq!(b.blur_radius, 20.0);
    }

    #[test]
    fn backdrop_dim_blur() {
        let b = Backdrop::dim_blur(0.3, 16.0);
        assert!(b.color.is_some());
        assert_eq!(b.color.unwrap().alpha(), 0.3);
        assert_eq!(b.blur_radius, 16.0);
    }

    #[test]
    fn backdrop_is_empty() {
        assert!(Backdrop::default().is_empty());
        assert!(!Backdrop::dim(0.5).is_empty());
        assert!(!Backdrop::blur(10.0).is_empty());
    }

    #[test]
    fn backdrop_color() {
        let b = Backdrop::color(Color::linear(1.0, 0.0, 0.0, 0.5));
        assert!(b.color.is_some());
        let c = b.color.unwrap();
        assert_eq!(c.linear_r(), 1.0);
        assert_eq!(c.alpha(), 0.5);
    }
}

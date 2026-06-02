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

use crate::api::Color;
use crate::math::Spring1D;

use super::screen_transition::ScreenTransitionResolution;
use super::text_measurer::TextMeasurer;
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
/// // iOS-style blur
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

/// Defines how an overlay transforms during entry/exit animation.
///
/// The transition describes the "away" state at `animation_progress = 0.0`.
/// At `animation_progress = 1.0`, the overlay is at identity (fully visible,
/// no transform applied).
///
/// # Examples
///
/// ```
/// use lumina::layout::OverlayTransition;
///
/// // Modal: scale up from 95% while fading in
/// let modal = OverlayTransition::scale_and_fade(0.95);
///
/// // Tooltip: fade in while sliding up 8px
/// let tooltip = OverlayTransition::fade()
///     .with_offset(0.0, 8.0);
///
/// // Dropdown: slide down from above
/// let dropdown = OverlayTransition::fade()
///     .with_offset(0.0, -20.0);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayTransition {
    /// Opacity at progress=0 (0.0 = transparent, 1.0 = opaque).
    ///
    /// Default: 0.0 (fade in from transparent)
    pub opacity: f32,

    /// Scale at progress=0 (1.0 = no scale change).
    ///
    /// Default: 1.0
    pub scale: f32,

    /// Scale anchor point as fraction of overlay size.
    ///
    /// `[0.0, 0.0]` = top-left, `[0.5, 0.5]` = center, `[1.0, 1.0]` = bottom-right.
    ///
    /// Default: `[0.5, 0.5]` (center)
    pub scale_anchor: [f32; 2],

    /// Offset in logical pixels at progress=0.
    ///
    /// The overlay animates from this offset to `[0, 0]`.
    ///
    /// Default: `[0.0, 0.0]`
    pub offset: [f32; 2],
}

impl Default for OverlayTransition {
    fn default() -> Self {
        Self {
            opacity: 0.0,
            scale: 1.0,
            scale_anchor: [0.5, 0.5],
            offset: [0.0, 0.0],
        }
    }
}

impl OverlayTransition {
    /// Creates a fade-only transition (opacity: 0 → 1).
    pub fn fade() -> Self {
        Self::default()
    }

    /// Creates a scale-only transition (no opacity change).
    ///
    /// # Arguments
    ///
    /// * `scale` - Scale factor at progress=0 (e.g., 0.95 for slight zoom-in)
    pub fn scale(scale: f32) -> Self {
        Self {
            opacity: 1.0,
            scale,
            ..Default::default()
        }
    }

    /// Creates a combined scale and fade transition.
    ///
    /// This is the most common modal animation: fade in while scaling up slightly.
    ///
    /// # Arguments
    ///
    /// * `scale` - Scale factor at progress=0 (typically 0.9-0.98)
    pub fn scale_and_fade(scale: f32) -> Self {
        Self {
            opacity: 0.0,
            scale,
            ..Default::default()
        }
    }

    /// Creates a modal-style transition that starts partially visible.
    ///
    /// Unlike `scale_and_fade` which starts from opacity 0, this starts at
    /// a higher opacity (like iOS modals) for immediate visual feedback.
    ///
    /// # Arguments
    ///
    /// * `scale` - Scale factor at progress=0 (typically 0.95-0.98)
    /// * `start_opacity` - Starting opacity at progress=0 (typically 0.3-0.5)
    pub fn modal(scale: f32, start_opacity: f32) -> Self {
        Self {
            opacity: start_opacity,
            scale,
            ..Default::default()
        }
    }

    /// Creates an offset-only transition (no opacity or scale change).
    ///
    /// The overlay slides from the specified offset to its final position.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal offset in logical pixels
    /// * `y` - Vertical offset in logical pixels
    pub fn offset(x: f32, y: f32) -> Self {
        Self {
            opacity: 1.0,
            offset: [x, y],
            ..Default::default()
        }
    }

    /// Sets the offset for this transition.
    pub fn with_offset(mut self, x: f32, y: f32) -> Self {
        self.offset = [x, y];
        self
    }

    /// Sets the scale anchor point for this transition.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal anchor (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical anchor (0.0 = top, 0.5 = center, 1.0 = bottom)
    pub fn with_anchor(mut self, x: f32, y: f32) -> Self {
        self.scale_anchor = [x, y];
        self
    }

    /// Combines this transition with another.
    ///
    /// Opacity values are multiplied, offsets are added, and scale values
    /// are multiplied. The anchor point is taken from `other` if it differs
    /// from center.
    pub fn combined(mut self, other: &OverlayTransition) -> Self {
        self.opacity *= other.opacity;
        self.scale *= other.scale;
        self.offset[0] += other.offset[0];
        self.offset[1] += other.offset[1];
        // Take non-center anchor if present
        if other.scale_anchor != [0.5, 0.5] {
            self.scale_anchor = other.scale_anchor;
        }
        self
    }

    /// Returns true if this is a no-op transition (identity at progress=0).
    pub fn is_identity(&self) -> bool {
        (self.opacity - 1.0).abs() < f32::EPSILON
            && (self.scale - 1.0).abs() < f32::EPSILON
            && self.offset[0].abs() < f32::EPSILON
            && self.offset[1].abs() < f32::EPSILON
    }

    /// Interpolates the transition values at the given progress.
    ///
    /// Returns `(opacity, scale, offset_x, offset_y)` interpolated between
    /// the away state (progress=0) and identity (progress=1).
    pub fn interpolate(&self, progress: f32) -> (f32, f32, f32, f32) {
        let opacity = self.opacity + (1.0 - self.opacity) * progress;
        let scale = self.scale + (1.0 - self.scale) * progress;
        let offset_x = self.offset[0] * (1.0 - progress);
        let offset_y = self.offset[1] * (1.0 - progress);
        (opacity, scale, offset_x, offset_y)
    }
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
///     traps_focus: true,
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

    /// Whether this overlay traps Tab/Shift+Tab focus navigation.
    ///
    /// When `true`, keyboard focus stays within this overlay's tree.
    ///
    /// Typical values:
    /// - Modal: `true` (accessibility requirement)
    /// - Tooltip: `false`
    /// - Dropdown: `true`
    pub traps_focus: bool,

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
    pub entry_transition: OverlayTransition,

    /// Transition for exit animation (progress 1 → 0).
    ///
    /// If `None`, uses `entry_transition` reversed.
    pub exit_transition: Option<OverlayTransition>,

    /// Spring physics for animation.
    ///
    /// Controls how quickly the overlay animates in/out.
    pub(crate) animation_spring: Spring1D,

    /// Current animation progress (0.0 = hidden, 1.0 = fully visible).
    ///
    /// This is updated by [`ViewTree::update_animations`].
    pub animation_progress: f32,

    /// Whether this overlay is closing (animating out).
    ///
    /// When `true`, the spring animates toward 0. When animation completes,
    /// the overlay is automatically removed.
    pub is_closing: bool,
}

impl std::fmt::Debug for OverlayLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayLayer")
            .field("key", &self.key)
            .field("tree", &"<ViewTree>")
            .field("backdrop", &self.backdrop)
            .field("blocks_pointer", &self.blocks_pointer)
            .field("traps_focus", &self.traps_focus)
            .field("z_index", &self.z_index)
            .field("layout_size", &self.layout_size)
            .field("animation_progress", &self.animation_progress)
            .field("is_closing", &self.is_closing)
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
    /// - Does not trap focus
    /// - Fade transition with smooth spring
    /// - Starts at progress=0 (hidden, will animate in)
    pub fn new(key: impl Into<String>, tree: ViewTree) -> Self {
        Self {
            key: key.into(),
            tree,
            layout_size: None,
            backdrop: None,
            blocks_pointer: false,
            traps_focus: false,
            z_index: 0,
            entry_transition: OverlayTransition::default(),
            exit_transition: None,
            animation_spring: Spring1D::new(0.0).configure(300.0, 1.0), // Smooth
            animation_progress: 0.0,
            is_closing: false,
        }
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

    /// Sets whether this overlay traps focus.
    pub fn traps_focus(mut self, traps: bool) -> Self {
        self.traps_focus = traps;
        self
    }

    /// Sets the entry transition (animation from hidden to visible).
    pub fn entry(mut self, transition: OverlayTransition) -> Self {
        self.entry_transition = transition;
        self
    }

    /// Sets the exit transition (animation from visible to hidden).
    ///
    /// If not set, the entry transition is used in reverse.
    pub fn exit(mut self, transition: OverlayTransition) -> Self {
        self.exit_transition = Some(transition);
        self
    }

    /// Sets the spring physics for entry/exit animation.
    pub fn spring(mut self, spring: Spring1D) -> Self {
        // Preserve the current position but update spring config
        let pos = self.animation_spring.current;
        self.animation_spring = spring;
        self.animation_spring.current = pos;
        self
    }

    /// Sets spring stiffness and damping directly.
    ///
    /// # Arguments
    ///
    /// * `stiffness` - Higher = faster (typical: 100-500)
    /// * `damping` - 1.0 = critically damped, <1.0 = bouncy
    pub fn spring_config(mut self, stiffness: f32, damping: f32) -> Self {
        self.animation_spring.stiffness = stiffness;
        self.animation_spring.damping = damping;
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
    /// - Scale + fade transition with snappy spring
    ///
    /// Settles in ~150ms with immediate visual response (initial velocity
    /// eliminates the slow acceleration phase of a spring starting from rest).
    pub fn as_modal(self, dim_opacity: f32) -> Self {
        self.backdrop(Backdrop::dim(dim_opacity))
            .blocks_pointer(true)
            .traps_focus(true)
            // Start at 40% opacity, 97% scale - animates to 100%/100%
            .entry(OverlayTransition::modal(0.97, 0.4))
            .spring_config(700.0, 1.0)
            .initial_velocity(3.0)
    }

    /// Convenience: configures as a tooltip with animation.
    ///
    /// - Pass-through (no blocking)
    /// - No backdrop
    /// - Fade + slight offset transition with snappy spring
    pub fn as_tooltip(self) -> Self {
        self.blocks_pointer(false)
            .traps_focus(false)
            .entry(OverlayTransition::fade().with_offset(0.0, 4.0))
            // ~300ms duration, critically damped for smooth approach
            .spring_config(400.0, 1.0)
    }

    /// Convenience: configures as a dropdown with animation.
    ///
    /// - Blocks pointer, traps focus
    /// - No backdrop
    /// - Fade + slide down transition
    pub fn as_dropdown(self) -> Self {
        self.blocks_pointer(true)
            .traps_focus(true)
            .entry(OverlayTransition::fade().with_offset(0.0, -8.0))
            // ~300ms duration, critically damped for smooth approach
            .spring_config(400.0, 1.0)
    }

    /// Returns the current transition to use based on closing state.
    pub fn current_transition(&self) -> &OverlayTransition {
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
            self.animation_progress > 0.01
        } else {
            self.animation_progress < 0.99
        }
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

    /// Updates the currently hovered view for tooltip tracking.
    fn set_hovered(&self, _view_id: Option<crate::api::ViewId>) {}

    /// Returns the next time the resolver needs a redraw (e.g., pending tooltip delay).
    ///
    /// The app runner can use this to schedule a `WaitUntil` wake-up so tooltip
    /// delays complete even when the cursor is stationary.
    fn next_wake(&self) -> Option<std::time::Instant> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_dim() {
        let b = Backdrop::dim(0.5);
        assert!(b.color.is_some());
        assert_eq!(b.color.unwrap().a, 0.5);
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
        assert_eq!(b.color.unwrap().a, 0.3);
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
        assert_eq!(c.r, 1.0);
        assert_eq!(c.a, 0.5);
    }
}

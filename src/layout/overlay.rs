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
            color: Some(Color::new(0.0, 0.0, 0.0, opacity)),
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
            color: Some(Color::new(0.0, 0.0, 0.0, opacity)),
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
    /// let backdrop = Backdrop::color(Color::new(0.0, 0.0, 0.5, 0.3)); // Blue tint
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
}

impl std::fmt::Debug for OverlayLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayLayer")
            .field("key", &self.key)
            .field("tree", &"<ViewTree>")
            .field("backdrop", &self.backdrop)
            .field("blocks_pointer", &self.blocks_pointer)
            .field("traps_focus", &self.traps_focus)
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
    pub fn new(key: impl Into<String>, tree: ViewTree) -> Self {
        Self {
            key: key.into(),
            tree,
            backdrop: None,
            blocks_pointer: false,
            traps_focus: false,
        }
    }

    /// Sets the backdrop effect.
    pub fn backdrop(mut self, backdrop: Backdrop) -> Self {
        self.backdrop = Some(backdrop);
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

    /// Convenience: configures as a modal (blocks pointer, traps focus, dim backdrop).
    pub fn as_modal(self, dim_opacity: f32) -> Self {
        self.backdrop(Backdrop::dim(dim_opacity))
            .blocks_pointer(true)
            .traps_focus(true)
    }

    /// Convenience: configures as a tooltip (no backdrop, pass-through).
    pub fn as_tooltip(self) -> Self {
        self.blocks_pointer(false).traps_focus(false)
    }

    /// Convenience: configures as a dropdown (blocks pointer, traps focus, no backdrop).
    pub fn as_dropdown(self) -> Self {
        self.blocks_pointer(true).traps_focus(true)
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
        let b = Backdrop::color(Color::new(1.0, 0.0, 0.0, 0.5));
        assert!(b.color.is_some());
        let c = b.color.unwrap();
        assert_eq!(c.r, 1.0);
        assert_eq!(c.a, 0.5);
    }
}

//! The fundamental building block of UI composition.

use crate::api::{Color, Style, TextureId};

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
///         .background(Color::from_rgb(0.9, 0.1, 0.1))
///         .skew(0.3)
///         .corner_radius(4.0))
///
/// // Aged parchment panel (ornate/weathered style)
/// View::new()
///     .style(Style::new()
///         .background(Color::from_rgb(0.95, 0.9, 0.8))
///         .grunge_texture(TextureId(1), 0.4)
///         .wobbly_edges(1.5))
/// ```
pub struct View {
    /// Unique identifier for this view
    pub(crate) id: ViewId,
    /// Style properties
    pub(crate) style: Style,
    /// Child views
    pub(crate) children: Vec<View>,
    /// Click handler
    pub(crate) on_click: Option<Box<dyn Fn() + Send + Sync>>,
}

/// Unique identifier for a view in the view graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(pub(crate) u64);

impl View {
    /// Creates a new empty view.
    pub fn new() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            id: ViewId(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
            style: Style::new(),
            children: Vec::new(),
            on_click: None,
        }
    }

    /// Sets the style for this view.
    #[inline]
    pub fn style(mut self, style: Style) -> Self {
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

    // === Direct Style Shortcuts ===

    /// Sets the background color directly.
    #[inline]
    pub fn background(mut self, color: Color) -> Self {
        self.style.background = color;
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

    /// Sets a grunge/overlay texture.
    #[inline]
    pub fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        self.style.texture = texture;
        self.style.texture_mix = intensity;
        self
    }

    /// Sets SDF distortion for wobbly edges.
    #[inline]
    pub fn distortion(mut self, strength: f32) -> Self {
        self.style.distortion = strength;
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

    /// Sets the click handler.
    #[inline]
    pub fn on_click(mut self, handler: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Returns the view's unique ID.
    #[inline]
    pub fn id(&self) -> ViewId {
        self.id
    }
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}

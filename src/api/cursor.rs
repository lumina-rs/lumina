//! Cursor icon styles for platform-native mouse cursors.

use winit::window::CursorIcon;

/// Cursor icon style for a view.
///
/// When the pointer hovers over a view, the cursor changes to match the view's
/// cursor style. This provides visual feedback about interactive elements.
///
/// The variants mirror the W3C CSS cursor specification for cross-platform
/// compatibility.
///
/// # Example
///
/// ```ignore
/// // Clickable button with pointer cursor
/// View::new()
///     .style(Style::new()
///         .cursor(CursorStyle::Pointer)
///         .background(Color::BLUE));
///
/// // Text input with text cursor
/// View::new()
///     .style(Style::new()
///         .cursor(CursorStyle::Text));
///
/// // Draggable element
/// View::new()
///     .style(Style::new()
///         .cursor(CursorStyle::Grab));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[non_exhaustive]
pub enum CursorStyle {
    /// Platform-dependent default cursor (usually an arrow).
    #[default]
    Default,

    /// Context menu is available. Often an arrow with a small menu icon.
    ContextMenu,

    /// Help is available. Often a question mark or balloon.
    Help,

    /// Pointer indicating a link. The hand cursor.
    Pointer,

    /// Progress indicator. Processing but still interactive.
    Progress,

    /// Busy/wait cursor. Non-interactive processing.
    Wait,

    /// Cell selection (spreadsheets).
    Cell,

    /// Precise selection crosshair.
    Crosshair,

    /// Text selection I-beam cursor.
    Text,

    /// Vertical text selection.
    VerticalText,

    /// Alias/shortcut will be created.
    Alias,

    /// Something will be copied.
    Copy,

    /// Element can be moved.
    Move,

    /// Drop not allowed here.
    NoDrop,

    /// Action not allowed.
    NotAllowed,

    /// Element can be grabbed (open hand).
    Grab,

    /// Element is being grabbed (closed hand).
    Grabbing,

    /// East (right) edge resize.
    EResize,

    /// North (top) edge resize.
    NResize,

    /// Northeast corner resize.
    NeResize,

    /// Northwest corner resize.
    NwResize,

    /// South (bottom) edge resize.
    SResize,

    /// Southeast corner resize.
    SeResize,

    /// Southwest corner resize.
    SwResize,

    /// West (left) edge resize.
    WResize,

    /// Horizontal (east-west) resize.
    EwResize,

    /// Vertical (north-south) resize.
    NsResize,

    /// Diagonal northeast-southwest resize.
    NeswResize,

    /// Diagonal northwest-southeast resize.
    NwseResize,

    /// Column resize.
    ColResize,

    /// Row resize.
    RowResize,

    /// Scrolling in any direction (pan).
    AllScroll,

    /// Zoom in.
    ZoomIn,

    /// Zoom out.
    ZoomOut,
}

impl CursorStyle {
    /// Converts to winit's `CursorIcon`.
    ///
    /// This is used internally to set the platform cursor. Applications should
    /// call this when updating the window cursor based on hover state.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let cursor = view_tree.hovered_cursor();
    /// window.set_cursor(cursor.to_winit());
    /// ```
    #[inline]
    pub const fn to_winit(self) -> CursorIcon {
        match self {
            Self::Default => CursorIcon::Default,
            Self::ContextMenu => CursorIcon::ContextMenu,
            Self::Help => CursorIcon::Help,
            Self::Pointer => CursorIcon::Pointer,
            Self::Progress => CursorIcon::Progress,
            Self::Wait => CursorIcon::Wait,
            Self::Cell => CursorIcon::Cell,
            Self::Crosshair => CursorIcon::Crosshair,
            Self::Text => CursorIcon::Text,
            Self::VerticalText => CursorIcon::VerticalText,
            Self::Alias => CursorIcon::Alias,
            Self::Copy => CursorIcon::Copy,
            Self::Move => CursorIcon::Move,
            Self::NoDrop => CursorIcon::NoDrop,
            Self::NotAllowed => CursorIcon::NotAllowed,
            Self::Grab => CursorIcon::Grab,
            Self::Grabbing => CursorIcon::Grabbing,
            Self::EResize => CursorIcon::EResize,
            Self::NResize => CursorIcon::NResize,
            Self::NeResize => CursorIcon::NeResize,
            Self::NwResize => CursorIcon::NwResize,
            Self::SResize => CursorIcon::SResize,
            Self::SeResize => CursorIcon::SeResize,
            Self::SwResize => CursorIcon::SwResize,
            Self::WResize => CursorIcon::WResize,
            Self::EwResize => CursorIcon::EwResize,
            Self::NsResize => CursorIcon::NsResize,
            Self::NeswResize => CursorIcon::NeswResize,
            Self::NwseResize => CursorIcon::NwseResize,
            Self::ColResize => CursorIcon::ColResize,
            Self::RowResize => CursorIcon::RowResize,
            Self::AllScroll => CursorIcon::AllScroll,
            Self::ZoomIn => CursorIcon::ZoomIn,
            Self::ZoomOut => CursorIcon::ZoomOut,
        }
    }

    /// Converts to a CSS cursor value string.
    ///
    /// This is used for web/WASM applications to set the cursor via CSS.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::CursorStyle;
    ///
    /// assert_eq!(CursorStyle::Pointer.to_css(), "pointer");
    /// assert_eq!(CursorStyle::Text.to_css(), "text");
    /// ```
    #[inline]
    pub const fn to_css(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::ContextMenu => "context-menu",
            Self::Help => "help",
            Self::Pointer => "pointer",
            Self::Progress => "progress",
            Self::Wait => "wait",
            Self::Cell => "cell",
            Self::Crosshair => "crosshair",
            Self::Text => "text",
            Self::VerticalText => "vertical-text",
            Self::Alias => "alias",
            Self::Copy => "copy",
            Self::Move => "move",
            Self::NoDrop => "no-drop",
            Self::NotAllowed => "not-allowed",
            Self::Grab => "grab",
            Self::Grabbing => "grabbing",
            Self::EResize => "e-resize",
            Self::NResize => "n-resize",
            Self::NeResize => "ne-resize",
            Self::NwResize => "nw-resize",
            Self::SResize => "s-resize",
            Self::SeResize => "se-resize",
            Self::SwResize => "sw-resize",
            Self::WResize => "w-resize",
            Self::EwResize => "ew-resize",
            Self::NsResize => "ns-resize",
            Self::NeswResize => "nesw-resize",
            Self::NwseResize => "nwse-resize",
            Self::ColResize => "col-resize",
            Self::RowResize => "row-resize",
            Self::AllScroll => "all-scroll",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
        }
    }
}

impl From<CursorStyle> for CursorIcon {
    #[inline]
    fn from(style: CursorStyle) -> Self {
        style.to_winit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_default() {
        assert_eq!(CursorStyle::default(), CursorStyle::Default);
    }

    #[test]
    fn to_winit_conversion() {
        assert_eq!(CursorStyle::Default.to_winit(), CursorIcon::Default);
        assert_eq!(CursorStyle::Pointer.to_winit(), CursorIcon::Pointer);
        assert_eq!(CursorStyle::Text.to_winit(), CursorIcon::Text);
        assert_eq!(CursorStyle::Grab.to_winit(), CursorIcon::Grab);
        assert_eq!(CursorStyle::EwResize.to_winit(), CursorIcon::EwResize);
        assert_eq!(CursorStyle::NsResize.to_winit(), CursorIcon::NsResize);
    }

    #[test]
    fn from_trait_conversion() {
        let icon: CursorIcon = CursorStyle::Pointer.into();
        assert_eq!(icon, CursorIcon::Pointer);
    }

    #[test]
    fn to_css_conversion() {
        assert_eq!(CursorStyle::Default.to_css(), "default");
        assert_eq!(CursorStyle::Pointer.to_css(), "pointer");
        assert_eq!(CursorStyle::Text.to_css(), "text");
        assert_eq!(CursorStyle::Grab.to_css(), "grab");
        assert_eq!(CursorStyle::EwResize.to_css(), "ew-resize");
        assert_eq!(CursorStyle::NsResize.to_css(), "ns-resize");
        assert_eq!(CursorStyle::ContextMenu.to_css(), "context-menu");
        assert_eq!(CursorStyle::NotAllowed.to_css(), "not-allowed");
    }
}

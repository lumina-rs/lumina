//! Declarative macOS native window chrome configuration.
//!
//! These types are available on every target (including `wasm32`, Linux, and
//! Windows) so cross-platform apps can declare macOS window chrome without
//! `#[cfg(target_os = "macos")]` boilerplate. On non-macOS targets,
//! [`Renderer::apply_macos_chrome`](crate::Renderer::apply_macos_chrome) stores
//! the configuration and cleanly no-ops (returning `false`).

/// Configuration for a macOS window's titlebar and standard traffic-light
/// buttons (close, miniaturize, zoom).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct MacosTitlebarStyle {
    /// Extends the window's content view underneath the titlebar
    /// (`NSWindowStyleMask::FullSizeContentView`).
    pub full_size_content: bool,
    /// Makes the native titlebar background transparent so Lumina content
    /// (or behind-window vibrancy) paints seamlessly up to the top window edge.
    pub transparent_titlebar: bool,
    /// Hides the native title string while keeping the window title available
    /// to accessibility and Mission Control.
    pub hide_title: bool,
    /// Allows dragging the window by clicking and dragging any non-interactive
    /// background area (`NSWindow.movableByWindowBackground`).
    pub movable_by_background: bool,
    /// Optional `[x, y]` logical-point inset from the top-left of the window
    /// frame for the close / miniaturize / zoom traffic-light buttons.
    ///
    /// When set, [`Renderer::handle_window_event`](crate::Renderer::handle_window_event)
    /// automatically re-applies this inset on `Resized` and
    /// `ScaleFactorChanged` events, and leaves native macOS full-screen mode
    /// untouched.
    pub traffic_light_inset: Option<[f64; 2]>,
}

impl MacosTitlebarStyle {
    /// Returns a unified transparent titlebar preset (`full_size_content`,
    /// `transparent_titlebar`, and `hide_title` enabled).
    pub fn unified() -> Self {
        Self {
            full_size_content: true,
            transparent_titlebar: true,
            hide_title: true,
            movable_by_background: false,
            traffic_light_inset: None,
        }
    }

    /// Builds a [`MacosTitlebarStyle`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut style = Self::default();
        f(&mut style);
        style
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets [`Self::full_size_content`].
    pub fn with_full_size_content(mut self, enabled: bool) -> Self {
        self.full_size_content = enabled;
        self
    }

    /// Sets [`Self::transparent_titlebar`].
    pub fn with_transparent_titlebar(mut self, enabled: bool) -> Self {
        self.transparent_titlebar = enabled;
        self
    }

    /// Sets [`Self::hide_title`].
    pub fn with_hide_title(mut self, enabled: bool) -> Self {
        self.hide_title = enabled;
        self
    }

    /// Sets [`Self::movable_by_background`].
    pub fn with_movable_by_background(mut self, enabled: bool) -> Self {
        self.movable_by_background = enabled;
        self
    }

    /// Sets [`Self::traffic_light_inset`] to `Some([x, y])` logical points from
    /// the top-left of the window frame.
    pub fn with_traffic_light_inset(mut self, x: f64, y: f64) -> Self {
        self.traffic_light_inset = Some([x, y]);
        self
    }
}

/// Behind-window macOS `NSVisualEffectMaterial` selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MacosVibrancyMaterial {
    /// Material used behind standard window backgrounds.
    #[default]
    UnderWindowBackground,
    /// Material used behind window sidebars.
    Sidebar,
    /// Translucent heads-up display (HUD) material.
    HudWindow,
    /// Popover background material.
    Popover,
    /// In-line header or footer bar material.
    HeaderView,
    /// Window titlebar material.
    Titlebar,
    /// Context and pull-down menu material.
    Menu,
    /// Opaque-leaning window background material.
    WindowBackground,
    /// Content area background material.
    ContentBackground,
    /// Modal sheet material.
    Sheet,
    /// Full-screen modal UI material.
    FullScreenUI,
}

/// Active-state policy for a macOS behind-window vibrancy underlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MacosVibrancyState {
    /// Shows the vibrant look while the window is active and dims when inactive.
    #[default]
    FollowsWindowActiveState,
    /// Always renders the active vibrant look, even when the window is unfocused.
    Active,
    /// Always renders the inactive material appearance.
    Inactive,
}

/// Behind-window macOS `NSVisualEffectView` vibrancy configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct MacosVibrancy {
    /// The semantic AppKit vibrancy material.
    pub material: MacosVibrancyMaterial,
    /// Whether vibrancy follows window focus or stays pinned active/inactive.
    pub state: MacosVibrancyState,
    /// Optional layer corner radius in logical points applied to the vibrancy
    /// view's backing `CALayer`.
    pub corner_radius: Option<f64>,
}

impl MacosVibrancy {
    /// Creates a vibrancy configuration with `material` and default state.
    pub fn new(material: MacosVibrancyMaterial) -> Self {
        Self {
            material,
            state: MacosVibrancyState::default(),
            corner_radius: None,
        }
    }

    /// Builds a [`MacosVibrancy`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut vibrancy = Self::default();
        f(&mut vibrancy);
        vibrancy
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets [`Self::state`].
    pub fn with_state(mut self, state: MacosVibrancyState) -> Self {
        self.state = state;
        self
    }

    /// Sets [`Self::corner_radius`] in logical points.
    pub fn with_corner_radius(mut self, radius: f64) -> Self {
        self.corner_radius = Some(radius);
        self
    }
}

/// Stacking level for a macOS `NSWindow`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MacosWindowLevel {
    /// Standard application window level (`NSNormalWindowLevel`).
    #[default]
    Normal,
    /// Floating palette / HUD level above normal windows (`NSFloatingWindowLevel`).
    Floating,
    /// Status-item level above floating palettes (`NSStatusWindowLevel`).
    Status,
    /// Pop-up menu level (`NSPopUpMenuWindowLevel`).
    PopUpMenu,
}

/// Floating and utility-window styling for a macOS `NSWindow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MacosUtilityWindow {
    /// Stacking level of the window.
    pub level: MacosWindowLevel,
    /// Appears across all macOS Spaces (`NSWindowCollectionBehaviorCanJoinAllSpaces`).
    pub join_all_spaces: bool,
    /// May appear alongside full-screen apps (`NSWindowCollectionBehaviorFullScreenAuxiliary`).
    pub full_screen_auxiliary: bool,
    /// Automatically hides when the application loses active focus.
    pub hides_on_deactivate: bool,
    /// Whether macOS draws a drop shadow around the window frame (default `true`).
    pub has_shadow: bool,
}

impl Default for MacosUtilityWindow {
    fn default() -> Self {
        Self {
            level: MacosWindowLevel::Normal,
            join_all_spaces: false,
            full_screen_auxiliary: false,
            hides_on_deactivate: false,
            has_shadow: true,
        }
    }
}

impl MacosUtilityWindow {
    /// Returns a floating utility-window preset (`MacosWindowLevel::Floating`,
    /// `full_screen_auxiliary: true`, `has_shadow: true`).
    pub fn floating() -> Self {
        Self {
            level: MacosWindowLevel::Floating,
            join_all_spaces: false,
            full_screen_auxiliary: true,
            hides_on_deactivate: false,
            has_shadow: true,
        }
    }

    /// Builds a [`MacosUtilityWindow`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut config = Self::default();
        f(&mut config);
        config
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Combined native macOS window chrome configuration passed to
/// [`Renderer::apply_macos_chrome`](crate::Renderer::apply_macos_chrome).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct MacosWindowChrome {
    /// Optional titlebar & traffic-light configuration. When `None`, the
    /// window's existing titlebar state is left unchanged.
    pub titlebar: Option<MacosTitlebarStyle>,
    /// Optional behind-window `NSVisualEffectView` vibrancy underlay. Passing
    /// `None` removes any previously installed Lumina vibrancy underlay.
    pub vibrancy: Option<MacosVibrancy>,
    /// Optional floating / utility-window styling. When `None`, the window's
    /// existing level and Spaces collection behavior are left unchanged.
    pub utility: Option<MacosUtilityWindow>,
}

impl MacosWindowChrome {
    /// Creates an empty [`MacosWindowChrome`] with no overrides.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a [`MacosWindowChrome`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut chrome = Self::default();
        f(&mut chrome);
        chrome
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets [`Self::titlebar`].
    pub fn with_titlebar(mut self, titlebar: MacosTitlebarStyle) -> Self {
        self.titlebar = Some(titlebar);
        self
    }

    /// Sets [`Self::vibrancy`].
    pub fn with_vibrancy(mut self, vibrancy: MacosVibrancy) -> Self {
        self.vibrancy = Some(vibrancy);
        self
    }

    /// Clears [`Self::vibrancy`] (`None`), removing any active vibrancy underlay.
    pub fn without_vibrancy(mut self) -> Self {
        self.vibrancy = None;
        self
    }

    /// Sets [`Self::utility`].
    pub fn with_utility(mut self, utility: MacosUtilityWindow) -> Self {
        self.utility = Some(utility);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_chrome_builders_compose_cleanly() {
        let chrome = MacosWindowChrome::new()
            .with_titlebar(
                MacosTitlebarStyle::unified()
                    .with_traffic_light_inset(14.0, 14.0)
                    .with_movable_by_background(false),
            )
            .with_vibrancy(
                MacosVibrancy::new(MacosVibrancyMaterial::Sidebar)
                    .with_state(MacosVibrancyState::Active)
                    .with_corner_radius(10.0),
            )
            .with_utility(MacosUtilityWindow::floating().with(|u| {
                u.join_all_spaces = true;
            }));

        assert_eq!(
            chrome.titlebar.as_ref().and_then(|t| t.traffic_light_inset),
            Some([14.0, 14.0])
        );
        assert_eq!(
            chrome
                .vibrancy
                .map(|v| (v.material, v.state, v.corner_radius)),
            Some((
                MacosVibrancyMaterial::Sidebar,
                MacosVibrancyState::Active,
                Some(10.0),
            ))
        );
        assert_eq!(
            chrome
                .utility
                .map(|u| (u.level, u.join_all_spaces, u.has_shadow)),
            Some((MacosWindowLevel::Floating, true, true))
        );

        let cleared = chrome.without_vibrancy();
        assert!(cleared.vibrancy.is_none());
    }
}

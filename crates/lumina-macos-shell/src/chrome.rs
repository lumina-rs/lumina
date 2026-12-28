//! Native macOS window chrome configuration and AppKit helpers.
//!
//! Covers unified transparent titlebars, custom traffic-light placement,
//! behind-window `NSVisualEffectView` vibrancy underlays, and floating utility
//! window levels and Spaces collection behavior. On non-macOS targets all
//! functions are safe no-ops returning `false`.

use raw_window_handle::HasWindowHandle;

/// Configuration for a macOS window's titlebar and standard traffic-light
/// buttons (close, miniaturize, zoom).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct TitlebarConfig {
    /// Extends the window's content view underneath the titlebar
    /// (`NSWindowStyleMask::FullSizeContentView`).
    pub full_size_content: bool,
    /// Makes the native titlebar background transparent so Lumina content
    /// (or behind-window vibrancy) paints seamlessly up to the top window edge.
    pub transparent_titlebar: bool,
    /// Hides the native title string (`NSWindowTitleVisibility::Hidden`) while
    /// keeping the window title available to accessibility and Mission Control.
    pub hide_title: bool,
    /// Allows dragging the window by clicking and dragging any non-interactive
    /// background area (`NSWindow.movableByWindowBackground`).
    pub movable_by_background: bool,
    /// Optional `[x, y]` logical-point inset from the top-left of the window
    /// frame for the close / miniaturize / zoom traffic-light buttons.
    ///
    /// For example, `[14.0, 14.0]` vertically centers the standard 16 pt
    /// macOS window buttons inside a 44 pt unified toolbar.
    pub traffic_light_inset: Option<[f64; 2]>,
}

impl TitlebarConfig {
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

    /// Builds a [`TitlebarConfig`] by mutating [`Self::default`] inside `f`.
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

/// Behind-window AppKit `NSVisualEffectMaterial` selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VibrancyMaterial {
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

/// Active-state policy for an `NSVisualEffectView` (`NSVisualEffectState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VibrancyState {
    /// Shows the vibrant look while the window is active and dims when inactive.
    #[default]
    FollowsWindowActiveState,
    /// Always renders the active vibrant look, even when the window is unfocused.
    Active,
    /// Always renders the inactive material appearance.
    Inactive,
}

/// Configuration for a behind-window macOS `NSVisualEffectView` vibrancy underlay.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct VibrancyConfig {
    /// The semantic AppKit vibrancy material.
    pub material: VibrancyMaterial,
    /// Whether vibrancy follows window focus or stays pinned active/inactive.
    pub state: VibrancyState,
    /// Optional layer corner radius in logical points applied to the vibrancy
    /// view's backing `CALayer`.
    pub corner_radius: Option<f64>,
}

impl VibrancyConfig {
    /// Creates a vibrancy configuration with `material` and default state.
    pub fn new(material: VibrancyMaterial) -> Self {
        Self {
            material,
            state: VibrancyState::default(),
            corner_radius: None,
        }
    }

    /// Builds a [`VibrancyConfig`] by mutating [`Self::default`] inside `f`.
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

/// Stacking level for a macOS `NSWindow`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WindowLevel {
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
pub struct UtilityWindowConfig {
    /// Stacking level of the window.
    pub level: WindowLevel,
    /// Appears across all macOS Spaces (`NSWindowCollectionBehaviorCanJoinAllSpaces`).
    pub join_all_spaces: bool,
    /// May appear alongside full-screen apps (`NSWindowCollectionBehaviorFullScreenAuxiliary`).
    pub full_screen_auxiliary: bool,
    /// Automatically hides when the application loses active focus.
    pub hides_on_deactivate: bool,
    /// Whether macOS draws a drop shadow around the window frame.
    pub has_shadow: bool,
}

impl Default for UtilityWindowConfig {
    fn default() -> Self {
        Self {
            level: WindowLevel::Normal,
            join_all_spaces: false,
            full_screen_auxiliary: false,
            hides_on_deactivate: false,
            has_shadow: true,
        }
    }
}

impl UtilityWindowConfig {
    /// Builds a [`UtilityWindowConfig`] by mutating [`Self::default`] inside `f`.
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

/// Applies macOS titlebar styling (and optional traffic-light inset) to `window`.
///
/// Returns `true` if the window was updated on macOS; returns `false` on
/// non-macOS targets, off the AppKit main thread, or when `window` does not
/// provide a `RawWindowHandle::AppKit`.
pub fn apply_titlebar(window: &impl HasWindowHandle, config: &TitlebarConfig) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_chrome::apply_titlebar(window, config)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, config);
        false
    }
}

/// Repositions the standard macOS traffic-light buttons (close, miniaturize,
/// zoom) to the `[x, y]` logical-point inset from the top-left of `window`.
///
/// Preserves macOS's standard inter-button spacing and cleanly no-ops while
/// `window` is in native macOS full-screen mode so the auto-hiding fullscreen
/// titlebar stays intact. Call this again after window resize or scale-factor
/// changes because AppKit resets button frames during titlebar relayout.
///
/// Returns `true` if the buttons were repositioned; returns `false` on
/// non-macOS targets, off the AppKit main thread, in full-screen mode, on
/// non-finite insets, or when the window has no standard window buttons.
pub fn reposition_traffic_lights(window: &impl HasWindowHandle, inset: [f64; 2]) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_chrome::reposition_traffic_lights(window, inset)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, inset);
        false
    }
}

/// Installs, updates, or removes a behind-window `NSVisualEffectView` vibrancy
/// underlay strictly behind `window`'s content view (`WinitView`).
///
/// Passing `Some(config)` reuses any existing Lumina vibrancy underlay view on
/// `window`, configures `BehindWindow` blending with the requested material and
/// state, and ensures the window and backing `CAMetalLayer` are non-opaque so
/// translucent Lumina surfaces reveal the desktop blur beneath them. Passing
/// `None` removes the underlay view cleanly.
///
/// Returns `true` if the window was updated on macOS; returns `false` on
/// non-macOS targets, off the AppKit main thread, or when `window` does not
/// provide a `RawWindowHandle::AppKit`.
pub fn set_window_vibrancy(window: &impl HasWindowHandle, config: Option<&VibrancyConfig>) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_chrome::set_window_vibrancy(window, config)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, config);
        false
    }
}

/// Applies floating / utility-window stacking level, Spaces collection
/// behavior, deactivation hiding, and shadow settings to `window`.
///
/// Returns `true` if the window was updated on macOS; returns `false` on
/// non-macOS targets, off the AppKit main thread, or when `window` does not
/// provide a `RawWindowHandle::AppKit`.
pub fn apply_utility_window(window: &impl HasWindowHandle, config: &UtilityWindowConfig) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_chrome::apply_utility_window(window, config)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, config);
        false
    }
}

/// Default macOS horizontal pitch (center-to-center / origin-to-origin)
/// between adjacent traffic-light buttons in logical points.
const DEFAULT_TRAFFIC_LIGHT_PITCH: f64 = 20.0;

/// Minimum sane measured inter-button pitch before falling back to the default.
const MIN_MEASURED_PITCH: f64 = 14.0;

/// Maximum sane measured inter-button pitch before falling back to the default.
const MAX_MEASURED_PITCH: f64 = 32.0;

/// Pure geometry helper computing `(origin_x, origin_y)` for `[close, mini, zoom]`
/// in the coordinate space of their shared `NSTitlebarView` superview.
pub(crate) fn compute_traffic_light_origins(
    superview_height: f64,
    is_flipped: bool,
    inset: [f64; 2],
    button_heights: [f64; 3],
    measured_pitch: f64,
) -> Option<[(f64, f64); 3]> {
    if !superview_height.is_finite()
        || !inset[0].is_finite()
        || !inset[1].is_finite()
        || button_heights.iter().any(|h| !h.is_finite() || *h < 0.0)
    {
        return None;
    }
    let x0 = inset[0].max(0.0);
    let y0 = inset[1].max(0.0);
    let pitch = if measured_pitch.is_finite()
        && (MIN_MEASURED_PITCH..=MAX_MEASURED_PITCH).contains(&measured_pitch)
    {
        measured_pitch
    } else {
        DEFAULT_TRAFFIC_LIGHT_PITCH
    };
    let h0 = button_heights[0];
    let origin_for = |idx: usize, h: f64| -> (f64, f64) {
        let x = x0 + (idx as f64) * pitch;
        let top = y0 + (h0 - h) * 0.5;
        let y = if is_flipped {
            top
        } else {
            superview_height - top - h
        };
        (x, y)
    };
    Some([
        origin_for(0, button_heights[0]),
        origin_for(1, button_heights[1]),
        origin_for(2, button_heights[2]),
    ])
}

#[cfg(target_os = "macos")]
mod macos_chrome {
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSAutoresizingMaskOptions, NSColor, NSFloatingWindowLevel, NSNormalWindowLevel,
        NSPopUpMenuWindowLevel, NSStatusWindowLevel, NSUserInterfaceItemIdentification, NSView,
        NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
        NSVisualEffectView, NSWindowButton, NSWindowCollectionBehavior, NSWindowOrderingMode,
        NSWindowStyleMask, NSWindowTitleVisibility,
    };
    use objc2_foundation::{NSPoint, NSRect, NSString};
    use raw_window_handle::HasWindowHandle;

    use super::{
        TitlebarConfig, UtilityWindowConfig, VibrancyConfig, VibrancyMaterial, VibrancyState,
        WindowLevel, compute_traffic_light_origins,
    };
    use crate::macos_impl::{visit_metal_layers, with_ns_view};

    /// Unique `NSUserInterfaceItemIdentifier` tagging the vibrancy underlay
    /// view owned by `lumina-macos-shell`.
    const VIBRANCY_VIEW_ID: &str = "lumina.macos_shell.vibrancy";

    fn view_superview(view: &NSView, _mtm: MainThreadMarker) -> Option<Retained<NSView>> {
        // SAFETY: Called on the AppKit main thread while `view` is borrowed and
        // live; AppKit returns an autoreleased/retained strong reference to the
        // current superview (or `nil`).
        #[allow(unsafe_code)]
        unsafe {
            view.superview()
        }
    }

    fn map_material(material: VibrancyMaterial) -> NSVisualEffectMaterial {
        match material {
            VibrancyMaterial::UnderWindowBackground => {
                NSVisualEffectMaterial::UnderWindowBackground
            }
            VibrancyMaterial::Sidebar => NSVisualEffectMaterial::Sidebar,
            VibrancyMaterial::HudWindow => NSVisualEffectMaterial::HUDWindow,
            VibrancyMaterial::Popover => NSVisualEffectMaterial::Popover,
            VibrancyMaterial::HeaderView => NSVisualEffectMaterial::HeaderView,
            VibrancyMaterial::Titlebar => NSVisualEffectMaterial::Titlebar,
            VibrancyMaterial::Menu => NSVisualEffectMaterial::Menu,
            VibrancyMaterial::WindowBackground => NSVisualEffectMaterial::WindowBackground,
            VibrancyMaterial::ContentBackground => NSVisualEffectMaterial::ContentBackground,
            VibrancyMaterial::Sheet => NSVisualEffectMaterial::Sheet,
            VibrancyMaterial::FullScreenUI => NSVisualEffectMaterial::FullScreenUI,
        }
    }

    fn map_state(state: VibrancyState) -> NSVisualEffectState {
        match state {
            VibrancyState::FollowsWindowActiveState => {
                NSVisualEffectState::FollowsWindowActiveState
            }
            VibrancyState::Active => NSVisualEffectState::Active,
            VibrancyState::Inactive => NSVisualEffectState::Inactive,
        }
    }

    pub(super) fn apply_titlebar(window: &impl HasWindowHandle, config: &TitlebarConfig) -> bool {
        with_ns_view(window, |view, mtm| {
            let Some(ns_window) = view.window() else {
                return false;
            };

            let current_mask = ns_window.styleMask();
            let mut desired_mask = current_mask;
            if config.full_size_content {
                desired_mask.insert(NSWindowStyleMask::FullSizeContentView);
            } else {
                desired_mask.remove(NSWindowStyleMask::FullSizeContentView);
            }
            if desired_mask != current_mask {
                ns_window.setStyleMask(desired_mask);
            }

            ns_window.setTitlebarAppearsTransparent(config.transparent_titlebar);
            ns_window.setTitleVisibility(if config.hide_title {
                NSWindowTitleVisibility::Hidden
            } else {
                NSWindowTitleVisibility::Visible
            });
            ns_window.setMovableByWindowBackground(config.movable_by_background);

            // Re-sync any vibrancy underlay frame in case `FullSizeContentView`
            // changed the content view's geometry.
            sync_existing_vibrancy_frame(view, mtm);

            if let Some(inset) = config.traffic_light_inset {
                let _ = reposition_traffic_lights_on_window(&ns_window, inset, mtm);
            }
            true
        })
        .unwrap_or(false)
    }

    pub(super) fn reposition_traffic_lights(
        window: &impl HasWindowHandle,
        inset: [f64; 2],
    ) -> bool {
        with_ns_view(window, |view, mtm| {
            let Some(ns_window) = view.window() else {
                return false;
            };
            reposition_traffic_lights_on_window(&ns_window, inset, mtm)
        })
        .unwrap_or(false)
    }

    fn reposition_traffic_lights_on_window(
        ns_window: &objc2_app_kit::NSWindow,
        inset: [f64; 2],
        mtm: MainThreadMarker,
    ) -> bool {
        if !inset[0].is_finite() || !inset[1].is_finite() {
            return false;
        }
        // Leave macOS's auto-hiding fullscreen titlebar layout untouched.
        if ns_window
            .styleMask()
            .contains(NSWindowStyleMask::FullScreen)
        {
            return false;
        }

        let Some(close) = ns_window.standardWindowButton(NSWindowButton::CloseButton) else {
            return false;
        };
        let Some(mini) = ns_window.standardWindowButton(NSWindowButton::MiniaturizeButton) else {
            return false;
        };
        let Some(zoom) = ns_window.standardWindowButton(NSWindowButton::ZoomButton) else {
            return false;
        };

        let Some(titlebar_view) = view_superview(&close, mtm) else {
            return false;
        };

        let close_frame = close.frame();
        let mini_frame = mini.frame();
        let zoom_frame = zoom.frame();
        let measured_pitch = mini_frame.origin.x - close_frame.origin.x;

        // If the requested vertical inset places the buttons below the default
        // 28 pt `NSTitlebarContainerView`, expand the container downward from
        // the window's top edge so neither the buttons nor their hover tracking
        // areas clip.
        let required_height = inset[1].max(0.0) + close_frame.size.height + 4.0;
        if let Some(container) = view_superview(&titlebar_view, mtm) {
            let mut container_frame = container.frame();
            if required_height > container_frame.size.height {
                let delta = required_height - container_frame.size.height;
                let parent_flipped = view_superview(&container, mtm)
                    .map(|p| p.isFlipped())
                    .unwrap_or(false);
                if !parent_flipped {
                    container_frame.origin.y -= delta;
                }
                container_frame.size.height = required_height;
                container.setFrame(container_frame);
                titlebar_view.setFrame(container.bounds());
            }
        }

        let superview_height = titlebar_view.bounds().size.height;
        let is_flipped = titlebar_view.isFlipped();
        let Some(origins) = compute_traffic_light_origins(
            superview_height,
            is_flipped,
            inset,
            [
                close_frame.size.height,
                mini_frame.size.height,
                zoom_frame.size.height,
            ],
            measured_pitch,
        ) else {
            return false;
        };

        close.setFrameOrigin(NSPoint::new(origins[0].0, origins[0].1));
        mini.setFrameOrigin(NSPoint::new(origins[1].0, origins[1].1));
        zoom.setFrameOrigin(NSPoint::new(origins[2].0, origins[2].1));
        true
    }

    fn find_vibrancy_view(superview: &NSView) -> Option<Retained<NSVisualEffectView>> {
        let target_id = NSString::from_str(VIBRANCY_VIEW_ID);
        for sub in superview.subviews().iter() {
            if sub
                .identifier()
                .is_some_and(|existing| existing == target_id)
                && let Ok(vev) = sub.downcast::<NSVisualEffectView>()
            {
                return Some(vev);
            }
        }
        None
    }

    fn sync_existing_vibrancy_frame(content_view: &NSView, mtm: MainThreadMarker) {
        if let Some(superview) = view_superview(content_view, mtm)
            && let Some(vev) = find_vibrancy_view(&superview)
        {
            vev.setFrame(content_view.frame());
        }
    }

    pub(super) fn set_window_vibrancy(
        window: &impl HasWindowHandle,
        config: Option<&VibrancyConfig>,
    ) -> bool {
        with_ns_view(window, |content_view, mtm| {
            let Some(ns_window) = content_view.window() else {
                return false;
            };
            let Some(superview) = view_superview(content_view, mtm) else {
                return false;
            };

            let existing = find_vibrancy_view(&superview);

            let Some(cfg) = config else {
                if let Some(vev) = existing {
                    vev.removeFromSuperview();
                }
                return true;
            };

            let target_frame: NSRect = content_view.frame();
            let vev = match existing {
                Some(vev) => {
                    vev.setFrame(target_frame);
                    vev
                }
                None => {
                    let vev = NSVisualEffectView::initWithFrame(mtm.alloc(), target_frame);
                    let ident = NSString::from_str(VIBRANCY_VIEW_ID);
                    vev.setIdentifier(Some(&ident));
                    vev.setAutoresizingMask(
                        NSAutoresizingMaskOptions::ViewWidthSizable
                            | NSAutoresizingMaskOptions::ViewHeightSizable,
                    );
                    // Insert strictly below `WinitView` so Lumina renders over
                    // the blurred backdrop and continues receiving all input.
                    superview.addSubview_positioned_relativeTo(
                        &vev,
                        NSWindowOrderingMode::Below,
                        Some(content_view),
                    );
                    vev
                }
            };

            vev.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            vev.setMaterial(map_material(cfg.material));
            vev.setState(map_state(cfg.state));
            vev.setWantsLayer(true);

            if let Some(layer) = vev.layer() {
                if let Some(radius) = cfg.corner_radius
                    && radius.is_finite()
                    && radius > 0.0
                {
                    layer.setCornerRadius(radius);
                    layer.setMasksToBounds(true);
                } else {
                    layer.setCornerRadius(0.0);
                    layer.setMasksToBounds(false);
                }
            }

            // Ensure the window background and Metal swapchain layer remain
            // non-opaque so translucent Lumina pixels reveal the vibrancy view.
            ns_window.setOpaque(false);
            let clear = NSColor::clearColor();
            ns_window.setBackgroundColor(Some(&clear));
            if let Some(root_layer) = content_view.layer() {
                root_layer.setOpaque(false);
                visit_metal_layers(&root_layer, |metal| {
                    metal.setOpaque(false);
                });
            }

            true
        })
        .unwrap_or(false)
    }

    pub(super) fn apply_utility_window(
        window: &impl HasWindowHandle,
        config: &UtilityWindowConfig,
    ) -> bool {
        with_ns_view(window, |view, _mtm| {
            let Some(ns_window) = view.window() else {
                return false;
            };

            let level = match config.level {
                WindowLevel::Normal => NSNormalWindowLevel,
                WindowLevel::Floating => NSFloatingWindowLevel,
                WindowLevel::Status => NSStatusWindowLevel,
                WindowLevel::PopUpMenu => NSPopUpMenuWindowLevel,
            };
            ns_window.setLevel(level);

            // Clear mutually exclusive Space / FullScreen flags before setting
            // the requested bits so AppKit never raises an inconsistency
            // exception on resizable windows that default to FullScreenPrimary.
            let mut behavior = ns_window.collectionBehavior();
            if config.join_all_spaces {
                behavior.remove(NSWindowCollectionBehavior::MoveToActiveSpace);
                behavior.insert(NSWindowCollectionBehavior::CanJoinAllSpaces);
            } else {
                behavior.remove(NSWindowCollectionBehavior::CanJoinAllSpaces);
            }
            if config.full_screen_auxiliary {
                behavior.remove(
                    NSWindowCollectionBehavior::FullScreenPrimary
                        | NSWindowCollectionBehavior::FullScreenNone,
                );
                behavior.insert(NSWindowCollectionBehavior::FullScreenAuxiliary);
            } else {
                behavior.remove(NSWindowCollectionBehavior::FullScreenAuxiliary);
            }
            ns_window.setCollectionBehavior(behavior);

            ns_window.setHidesOnDeactivate(config.hides_on_deactivate);
            ns_window.setHasShadow(config.has_shadow);
            true
        })
        .unwrap_or(false)
    }
}

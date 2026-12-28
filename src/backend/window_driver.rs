//! Internal window-driver seam for [`Renderer`](super::Renderer).
//!
//! Separates window-system integration into explicit driver variants instead of
//! storing a concrete `winit::window::Window` + `WinitState` and sprinkling
//! `#[cfg(target_arch = "wasm32")]` arms across [`Renderer`](super::Renderer):
//! - [`WinitDriver`] (native desktop, Android, iOS)
//! - [`WebDriver`] (browser canvas on `wasm32`)
//! - [`BackendDriver`] (host-supplied [`PlatformBackend`])

use std::sync::Arc;

use crate::api::{CursorStyle, PlatformOutput, SafeAreaInsets, TextInputEvent};
use crate::backend::{PlatformBackend, PlatformCapabilities, RedrawWaker};
use crate::layout::{InteractionContext, Rect, ViewTree};

/// Internal window integration driver owned by [`Renderer`](super::Renderer).
pub(crate) enum WindowDriver {
    /// No window or host backend attached (headless or raw surface target).
    None,
    /// Native winit window driver (desktop, Android, iOS).
    #[cfg(not(target_arch = "wasm32"))]
    Winit(Box<WinitDriver>),
    /// Browser canvas driver on `wasm32` (cursor, WebIme, WebA11y, VisualViewport).
    #[cfg(target_arch = "wasm32")]
    Web(Box<WebDriver>),
    /// Host-supplied platform backend for embedded rendering.
    Backend(BackendDriver),
}

impl WindowDriver {
    /// Creates an empty driver with no attached window or backend.
    pub(crate) fn none() -> Self {
        Self::None
    }

    /// Requests that the active window or host schedule another frame.
    pub(crate) fn request_redraw(&self) {
        match self {
            Self::None => {}
            #[cfg(not(target_arch = "wasm32"))]
            Self::Winit(driver) => driver.window.request_redraw(),
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => driver.window.request_redraw(),
            Self::Backend(driver) => driver.backend.request_redraw(),
        }
    }

    /// Returns `(content_x, content_y, width, height, scale_factor)` if the
    /// active driver exposes window positioning and geometry.
    pub(crate) fn content_origin(&self) -> Option<(i32, i32, u32, u32, f64)> {
        match self {
            Self::None => None,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Winit(driver) => {
                let pos = driver.window.inner_position().ok()?;
                let size = driver.window.inner_size();
                let scale = driver.window.scale_factor();
                Some((pos.x, pos.y, size.width, size.height, scale))
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => {
                let pos = driver.window.inner_position().ok()?;
                let size = driver.window.inner_size();
                let scale = driver.window.scale_factor();
                Some((pos.x, pos.y, size.width, size.height, scale))
            }
            Self::Backend(driver) => {
                let (x, y) = driver.backend.position()?;
                let (width, height) = driver.backend.size();
                let scale = driver.backend.scale_factor();
                Some((x, y, width, height, scale))
            }
        }
    }

    /// Requests a new logical content size from the windowing system or host.
    pub(crate) fn request_inner_size(&self, width: f32, height: f32) -> bool {
        if !width.is_finite() || !height.is_finite() || width < 1.0 || height < 1.0 {
            return false;
        }
        match self {
            Self::None => false,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Winit(driver) => {
                let _ = driver
                    .window
                    .request_inner_size(winit::dpi::LogicalSize::new(width, height));
                true
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => {
                let _ = driver
                    .window
                    .request_inner_size(winit::dpi::LogicalSize::new(width, height));
                true
            }
            Self::Backend(driver) => driver.backend.request_inner_size(width, height),
        }
    }

    /// Applies cursor and IME state from `output` to the active driver.
    pub(crate) fn apply_platform_output(&mut self, output: &PlatformOutput, fallback_scale: f32) {
        #[cfg(not(target_os = "android"))]
        let _ = fallback_scale;
        match self {
            Self::None => {}
            #[cfg(not(target_arch = "wasm32"))]
            Self::Winit(driver) => driver.apply_platform_output(output, fallback_scale),
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => driver.apply_platform_output(output),
            Self::Backend(driver) => driver.apply_platform_output(output),
        }
    }

    /// Forwards a winit window event to the desktop AccessKit adapter if active.
    pub(crate) fn process_winit_event(&mut self, event: &winit::event::WindowEvent) {
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Self::Winit(driver) = self
            && let Some(bridge) = &mut driver.a11y_bridge
        {
            bridge.process_event(&driver.window, event);
        }
        #[cfg(any(not(feature = "a11y"), target_arch = "wasm32"))]
        let _ = event;
    }

    /// Marks the active accessibility bridge dirty so the next frame republishes.
    pub(crate) fn mark_a11y_dirty(&mut self) {
        match self {
            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            Self::Winit(driver) => {
                if let Some(bridge) = &mut driver.a11y_bridge {
                    bridge.mark_dirty();
                }
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => {
                if let Some(bridge) = &mut driver.web_a11y {
                    bridge.mark_dirty();
                }
            }
            _ => {}
        }
    }

    /// Drains pending assistive-technology actions and stages/publishes the
    /// accessibility tree for this frame.
    pub(crate) fn sync_accessibility(
        &mut self,
        tree: &mut ViewTree,
        interaction_state: &mut InteractionContext,
    ) {
        match self {
            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            Self::Winit(driver) => {
                if let Some(bridge) = &mut driver.a11y_bridge {
                    let actions = bridge.drain_actions(tree);
                    if !actions.is_empty() {
                        crate::api::batch(|| {
                            for action in actions {
                                tree.perform_accessibility_action(interaction_state, action);
                            }
                        });
                        bridge.mark_dirty();
                    }
                    let focused = tree.accessibility_focus(interaction_state);
                    bridge.stage(tree, focused);
                }
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => {
                if let Some(bridge) = &mut driver.web_a11y {
                    let actions = bridge.drain_actions(tree);
                    if !actions.is_empty() {
                        crate::api::batch(|| {
                            for action in actions {
                                tree.perform_accessibility_action(interaction_state, action);
                            }
                        });
                        bridge.mark_dirty();
                    }
                    let focused = tree.accessibility_focus(interaction_state);
                    // While a text field is focused the hidden input holds DOM
                    // focus for typing and composition; taking it would close
                    // the soft keyboard.
                    let focus_owner = if driver.web_ime.as_ref().is_some_and(|ime| ime.is_enabled())
                    {
                        crate::a11y::DomFocusOwner::TextInput
                    } else {
                        crate::a11y::DomFocusOwner::Bridge
                    };
                    if let Err(error) = bridge.update(tree, focused, focus_owner) {
                        tracing::warn!(%error, "web accessibility tree not published");
                    }
                }
            }
            _ => {
                let _ = (tree, interaction_state);
            }
        }
    }

    /// Publishes staged desktop AccessKit text runs after the frame's text
    /// has been shaped and drawn, or discards them if the frame failed.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    pub(crate) fn finish_accessibility(
        &mut self,
        compositor: &crate::compositor::Compositor,
        drawn_ok: bool,
    ) {
        if let Self::Winit(driver) = self
            && let Some(bridge) = &mut driver.a11y_bridge
        {
            if drawn_ok {
                bridge.publish(compositor);
            } else {
                bridge.discard_staged();
            }
        }
    }

    /// Drains queued non-winit text input events from mobile or web IME drivers.
    pub(crate) fn drain_text_input(&mut self) -> Vec<TextInputEvent> {
        match self {
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => driver.drain_text_input(),
            #[cfg(target_os = "android")]
            Self::Winit(driver) => driver.drain_text_input(),
            #[cfg(target_os = "ios")]
            Self::Winit(driver) => driver.drain_text_input(),
            _ => Vec::new(),
        }
    }

    /// Restores browser DOM focus to its rightful owner after winit handles a
    /// canvas press (`WebDriver` only; no-op elsewhere).
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn settle_dom_focus(&self) {
        if let Self::Web(driver) = self {
            let ime_enabled = driver.web_ime.as_ref().is_some_and(|ime| ime.is_enabled());
            if let Some(ime) = &driver.web_ime {
                ime.settle_focus();
            }
            if !ime_enabled && let Some(bridge) = &driver.web_a11y {
                bridge.keep_dom_focus();
            }
        }
    }

    /// Window regions obscured by platform UI, in logical pixels.
    pub(crate) fn safe_area_insets(&self, fallback_scale: f32) -> SafeAreaInsets {
        match self {
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => {
                let _ = fallback_scale;
                driver
                    .web_viewport
                    .as_ref()
                    .map(|w| w.insets())
                    .unwrap_or(SafeAreaInsets::ZERO)
            }
            #[cfg(target_os = "android")]
            Self::Winit(driver) => driver.safe_area_insets(fallback_scale),
            #[cfg(target_os = "ios")]
            Self::Winit(driver) => {
                let _ = fallback_scale;
                driver.safe_area_insets()
            }
            _ => {
                let _ = fallback_scale;
                SafeAreaInsets::ZERO
            }
        }
    }

    /// Returns a redraw waker for asynchronous background work if the active
    /// driver supports cross-thread wakeups.
    pub(crate) fn redraw_waker(&self) -> Option<RedrawWaker> {
        match self {
            Self::None => None,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Winit(driver) => {
                let wake = Arc::clone(&driver.window);
                Some(Arc::new(move || wake.request_redraw()))
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(_) => None,
            Self::Backend(driver) => driver.backend.redraw_waker(),
        }
    }

    /// Capabilities supported by the currently attached window driver.
    pub(crate) fn capabilities(&self) -> PlatformCapabilities {
        match self {
            Self::None => PlatformCapabilities::none(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Winit(driver) => {
                #[cfg(not(feature = "a11y"))]
                let _ = driver;
                PlatformCapabilities {
                    cursor: true,
                    ime: true,
                    resize: true,
                    position: true,
                    #[cfg(feature = "a11y")]
                    accessibility: driver.a11y_bridge.is_some(),
                    #[cfg(not(feature = "a11y"))]
                    accessibility: false,
                }
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => PlatformCapabilities {
                cursor: true,
                ime: driver.web_ime.is_some(),
                resize: true,
                position: true,
                accessibility: driver.web_a11y.is_some(),
            },
            Self::Backend(driver) => driver.capabilities,
        }
    }

    /// Releases the attached window, accessibility bridge, and window-bound
    /// drivers on surface suspend/detach.
    pub(crate) fn release(&mut self) {
        #[cfg(target_os = "android")]
        if let Self::Winit(driver) = self
            && let Some(ime) = &mut driver.android_ime
        {
            ime.end_session();
        }
        #[cfg(target_os = "ios")]
        if let Self::Winit(driver) = self
            && let Some(ime) = &mut driver.ios_ime
        {
            ime.end_session();
        }
        *self = Self::None;
    }

    /// Returns a cloned winit window handle if a winit/web driver is active.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn winit_window(&self) -> Option<&Arc<winit::window::Window>> {
        match self {
            Self::Web(driver) => Some(&driver.window),
            _ => None,
        }
    }

    /// Returns a shared reference to the attached host backend, if any.
    pub(crate) fn backend(&self) -> Option<&dyn PlatformBackend> {
        match self {
            Self::Backend(driver) => Some(driver.backend.as_ref()),
            _ => None,
        }
    }

    /// Returns a mutable reference to the attached host backend, if any.
    pub(crate) fn backend_mut(&mut self) -> Option<&mut dyn PlatformBackend> {
        match self {
            Self::Backend(driver) => Some(driver.backend.as_mut()),
            _ => None,
        }
    }

    /// Reports whether the attached window or host is currently inside an
    /// interactive OS live-resize drag (macOS `NSWindow.inLiveResize`).
    pub(crate) fn is_in_live_resize(&self) -> bool {
        match self {
            Self::None => false,
            #[cfg(target_os = "macos")]
            Self::Winit(driver) => lumina_macos_shell::is_in_live_resize(driver.window.as_ref()),
            #[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos")))]
            Self::Winit(_) => false,
            #[cfg(target_arch = "wasm32")]
            Self::Web(_) => false,
            Self::Backend(driver) => driver.backend.is_in_live_resize(),
        }
    }

    /// Toggles transactional presentation (`CAMetalLayer.presentsWithTransaction`
    /// on macOS) on the active window's backing Metal layer or host backend.
    pub(crate) fn set_transactional_present(&mut self, enabled: bool) -> bool {
        match self {
            Self::None => false,
            #[cfg(target_os = "macos")]
            Self::Winit(driver) => {
                lumina_macos_shell::set_presents_with_transaction(driver.window.as_ref(), enabled)
            }
            #[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos")))]
            Self::Winit(_) => {
                let _ = enabled;
                false
            }
            #[cfg(target_arch = "wasm32")]
            Self::Web(_) => {
                let _ = enabled;
                false
            }
            Self::Backend(driver) => driver.backend.set_transactional_present(enabled),
        }
    }

    /// Applies native macOS window chrome (titlebar, traffic lights, vibrancy,
    /// and utility-window styling) to the attached winit window.
    pub(crate) fn apply_macos_chrome(&self, chrome: &crate::api::MacosWindowChrome) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Self::Winit(driver) = self else {
                return false;
            };
            let window = driver.window.as_ref();
            let mut applied = false;

            if let Some(titlebar) = &chrome.titlebar {
                let cfg = lumina_macos_shell::TitlebarConfig::build(|c| {
                    c.full_size_content = titlebar.full_size_content;
                    c.transparent_titlebar = titlebar.transparent_titlebar;
                    c.hide_title = titlebar.hide_title;
                    c.movable_by_background = titlebar.movable_by_background;
                    c.traffic_light_inset = titlebar.traffic_light_inset;
                });
                applied |= lumina_macos_shell::apply_titlebar(window, &cfg);
            }

            let vibrancy_cfg = chrome.vibrancy.map(|v| {
                let material = match v.material {
                    crate::api::MacosVibrancyMaterial::UnderWindowBackground => {
                        lumina_macos_shell::VibrancyMaterial::UnderWindowBackground
                    }
                    crate::api::MacosVibrancyMaterial::Sidebar => {
                        lumina_macos_shell::VibrancyMaterial::Sidebar
                    }
                    crate::api::MacosVibrancyMaterial::HudWindow => {
                        lumina_macos_shell::VibrancyMaterial::HudWindow
                    }
                    crate::api::MacosVibrancyMaterial::Popover => {
                        lumina_macos_shell::VibrancyMaterial::Popover
                    }
                    crate::api::MacosVibrancyMaterial::HeaderView => {
                        lumina_macos_shell::VibrancyMaterial::HeaderView
                    }
                    crate::api::MacosVibrancyMaterial::Titlebar => {
                        lumina_macos_shell::VibrancyMaterial::Titlebar
                    }
                    crate::api::MacosVibrancyMaterial::Menu => {
                        lumina_macos_shell::VibrancyMaterial::Menu
                    }
                    crate::api::MacosVibrancyMaterial::WindowBackground => {
                        lumina_macos_shell::VibrancyMaterial::WindowBackground
                    }
                    crate::api::MacosVibrancyMaterial::ContentBackground => {
                        lumina_macos_shell::VibrancyMaterial::ContentBackground
                    }
                    crate::api::MacosVibrancyMaterial::Sheet => {
                        lumina_macos_shell::VibrancyMaterial::Sheet
                    }
                    crate::api::MacosVibrancyMaterial::FullScreenUI => {
                        lumina_macos_shell::VibrancyMaterial::FullScreenUI
                    }
                };
                let state = match v.state {
                    crate::api::MacosVibrancyState::FollowsWindowActiveState => {
                        lumina_macos_shell::VibrancyState::FollowsWindowActiveState
                    }
                    crate::api::MacosVibrancyState::Active => {
                        lumina_macos_shell::VibrancyState::Active
                    }
                    crate::api::MacosVibrancyState::Inactive => {
                        lumina_macos_shell::VibrancyState::Inactive
                    }
                };
                lumina_macos_shell::VibrancyConfig::build(|c| {
                    c.material = material;
                    c.state = state;
                    c.corner_radius = v.corner_radius;
                })
            });
            applied |= lumina_macos_shell::set_window_vibrancy(window, vibrancy_cfg.as_ref());

            if let Some(utility) = &chrome.utility {
                let level = match utility.level {
                    crate::api::MacosWindowLevel::Normal => lumina_macos_shell::WindowLevel::Normal,
                    crate::api::MacosWindowLevel::Floating => {
                        lumina_macos_shell::WindowLevel::Floating
                    }
                    crate::api::MacosWindowLevel::Status => lumina_macos_shell::WindowLevel::Status,
                    crate::api::MacosWindowLevel::PopUpMenu => {
                        lumina_macos_shell::WindowLevel::PopUpMenu
                    }
                };
                let cfg = lumina_macos_shell::UtilityWindowConfig::build(|c| {
                    c.level = level;
                    c.join_all_spaces = utility.join_all_spaces;
                    c.full_screen_auxiliary = utility.full_screen_auxiliary;
                    c.hides_on_deactivate = utility.hides_on_deactivate;
                    c.has_shadow = utility.has_shadow;
                });
                applied |= lumina_macos_shell::apply_utility_window(window, &cfg);
            }

            applied
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = chrome;
            false
        }
    }

    /// Re-applies a custom macOS traffic-light inset after resize or scale changes.
    pub(crate) fn reposition_macos_traffic_lights(&self, inset: [f64; 2]) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Self::Winit(driver) = self else {
                return false;
            };
            lumina_macos_shell::reposition_traffic_lights(driver.window.as_ref(), inset)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = inset;
            false
        }
    }

    /// Initiates a native outbound OS drag-and-drop session from the attached window.
    pub(crate) fn begin_outbound_drag(&self, payload: &crate::api::OutboundDragPayload) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Self::Winit(driver) = self else {
                return false;
            };
            let shell_payload = lumina_macos_shell::OutboundDragPayload::build(|p| {
                p.items = payload
                    .items
                    .iter()
                    .map(|item| match item {
                        crate::api::OutboundDragItem::Text(s) => {
                            lumina_macos_shell::DragItem::Text(s.clone())
                        }
                        crate::api::OutboundDragItem::Url(u) => {
                            lumina_macos_shell::DragItem::Url(u.clone())
                        }
                        crate::api::OutboundDragItem::File(path) => {
                            lumina_macos_shell::DragItem::File(path.clone())
                        }
                    })
                    .collect();
                p.operations = payload
                    .operations
                    .iter()
                    .map(|op| match op {
                        crate::api::DragOperation::Copy => lumina_macos_shell::DragOperation::Copy,
                        crate::api::DragOperation::Move => lumina_macos_shell::DragOperation::Move,
                        crate::api::DragOperation::Link => lumina_macos_shell::DragOperation::Link,
                    })
                    .collect();
                p.label = payload.label.clone();
            });
            lumina_macos_shell::begin_dragging_session(driver.window.as_ref(), &shell_payload)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = payload;
            false
        }
    }
}

/// Native winit window driver (desktop, Android, iOS).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct WinitDriver {
    pub(crate) window: Arc<winit::window::Window>,
    platform_state: crate::platform::winit::WinitState,
    #[cfg(feature = "a11y")]
    pub(crate) a11y_bridge: Option<crate::a11y::AccessibilityBridge>,
    #[cfg(target_os = "android")]
    pub(crate) android_app: Option<winit::platform::android::activity::AndroidApp>,
    #[cfg(target_os = "android")]
    pub(crate) android_ime: Option<crate::platform::android::ime::AndroidIme>,
    #[cfg(target_os = "ios")]
    pub(crate) ios_ime: Option<crate::platform::ios::ime::IosIme>,
}

#[cfg(not(target_arch = "wasm32"))]
impl WinitDriver {
    pub(crate) fn new(window: Arc<winit::window::Window>) -> Self {
        #[cfg(target_os = "ios")]
        let ios_ime = {
            let mut ime = crate::platform::ios::ime::IosIme::new();
            let wake = Arc::clone(&window);
            ime.set_wake(move || wake.request_redraw());
            Some(ime)
        };
        Self {
            window,
            platform_state: crate::platform::winit::WinitState::new(),
            #[cfg(feature = "a11y")]
            a11y_bridge: None,
            #[cfg(target_os = "android")]
            android_app: None,
            #[cfg(target_os = "android")]
            android_ime: None,
            #[cfg(target_os = "ios")]
            ios_ime,
        }
    }

    fn apply_platform_output(&mut self, output: &PlatformOutput, fallback_scale: f32) {
        self.platform_state.apply(&self.window, output);
        #[cfg(target_os = "android")]
        if let Some(ime) = &mut self.android_ime {
            let scale = self.window.scale_factor() as f32;
            let scale = if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                fallback_scale
            };
            ime.apply(output, scale);
        }
        #[cfg(not(target_os = "android"))]
        let _ = fallback_scale;
        #[cfg(target_os = "ios")]
        if let Some(ime) = &mut self.ios_ime {
            ime.apply(&self.window, output);
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn attach_android_app(
        &mut self,
        app: winit::platform::android::activity::AndroidApp,
    ) {
        crate::platform::android::register_android_app(app.clone());
        if self.android_ime.is_none() {
            let mut ime = crate::platform::android::ime::AndroidIme::new(app.clone());
            let wake = Arc::clone(&self.window);
            ime.set_wake(move || wake.request_redraw());
            self.android_ime = Some(ime);
        }
        self.android_app = Some(app);
    }

    #[cfg(target_os = "android")]
    fn drain_text_input(&mut self) -> Vec<TextInputEvent> {
        match &mut self.android_ime {
            Some(ime) => ime.drain_events(),
            None => Vec::new(),
        }
    }

    #[cfg(target_os = "android")]
    fn safe_area_insets(&self, fallback_scale: f32) -> SafeAreaInsets {
        let scale = self.window.scale_factor() as f32;
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            fallback_scale
        };
        if let Some(app) = &self.android_app
            && let Some(insets) = lumina_android_platform::window_insets(app)
            && scale.is_finite()
            && scale > 0.0
        {
            return SafeAreaInsets {
                top: insets.top.max(0) as f32 / scale,
                right: insets.right.max(0) as f32 / scale,
                bottom: insets.bottom.max(0) as f32 / scale,
                left: insets.left.max(0) as f32 / scale,
            };
        }
        use winit::platform::android::WindowExtAndroid;
        let size = self.window.inner_size();
        let rect = self.window.content_rect();
        super::renderer::android_content_rect_insets(
            size.width,
            size.height,
            scale,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
        )
    }

    #[cfg(target_os = "ios")]
    fn drain_text_input(&mut self) -> Vec<TextInputEvent> {
        match &mut self.ios_ime {
            Some(ime) => ime.drain_events(),
            None => Vec::new(),
        }
    }

    #[cfg(target_os = "ios")]
    fn safe_area_insets(&self) -> SafeAreaInsets {
        let mut insets = lumina_ios_platform::safe_area_insets(&self.window)
            .map(|i| SafeAreaInsets {
                top: i.top,
                right: i.right,
                bottom: i.bottom,
                left: i.left,
            })
            .unwrap_or(SafeAreaInsets::ZERO);
        if let Some(ime) = &self.ios_ime {
            insets.bottom = insets.bottom.max(ime.keyboard_bottom_inset());
        }
        insets
    }
}

/// Browser canvas driver on `wasm32`.
///
/// Owns the winit canvas window, cursor state, hidden-input `WebIme` bridge,
/// DOM ARIA `WebAccessibilityBridge`, and `VisualViewportWatcher`.
#[cfg(target_arch = "wasm32")]
pub(crate) struct WebDriver {
    pub(crate) window: Arc<winit::window::Window>,
    platform_state: crate::platform::winit::WinitState,
    web_ime: Option<crate::web::WebIme>,
    web_ime_allowed: bool,
    web_a11y: Option<crate::a11y::WebAccessibilityBridge>,
    web_viewport: Option<crate::web::VisualViewportWatcher>,
}

#[cfg(target_arch = "wasm32")]
impl WebDriver {
    pub(crate) fn new(window: Arc<winit::window::Window>) -> Self {
        use winit::platform::web::WindowExtWebSys;

        let mut web_ime = None;
        let mut web_a11y = None;
        let mut web_viewport = None;

        match window.canvas() {
            Some(canvas) => {
                match crate::web::WebIme::new(&canvas) {
                    Ok(ime) => {
                        let wake = Arc::clone(&window);
                        ime.set_redraw_hook(move || wake.request_redraw());
                        web_ime = Some(ime);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "web text-input driver failed to initialize");
                    }
                }
                let wake = Arc::clone(&window);
                web_viewport =
                    crate::web::VisualViewportWatcher::new(move || wake.request_redraw());

                match crate::a11y::WebAccessibilityBridge::for_canvas(&canvas) {
                    Ok(bridge) => {
                        let wake = Arc::clone(&window);
                        bridge.set_redraw_hook(move || wake.request_redraw());
                        web_a11y = Some(bridge);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "web accessibility bridge failed to initialize");
                    }
                }
            }
            None => {
                tracing::warn!("window has no canvas; web IME and accessibility unavailable");
            }
        }

        Self {
            window,
            platform_state: crate::platform::winit::WinitState::new(),
            web_ime,
            web_ime_allowed: false,
            web_a11y,
            web_viewport,
        }
    }

    fn apply_platform_output(&mut self, output: &PlatformOutput) {
        self.platform_state.apply(&self.window, output);
        if let Some(ime) = &self.web_ime {
            if output.ime_allowed {
                ime.set_content_type(output.ime_content_type.unwrap_or_default());
                ime.set_field_identity(output.ime_field_identity.as_ref());
            }
            if output.ime_allowed != self.web_ime_allowed {
                self.web_ime_allowed = output.ime_allowed;
                if output.ime_allowed {
                    ime.enable();
                } else {
                    ime.disable();
                }
            } else if output.ime_summon {
                ime.summon_keyboard();
            }
            if output.ime_allowed {
                if let Some(rect) = &output.ime_cursor_rect {
                    ime.set_caret_rect(rect);
                }
                if let Some(surrounding) = &output.ime_surrounding_text {
                    ime.sync_surrounding_text(surrounding);
                }
            }
        }
        if let Some(bridge) = &mut self.web_a11y {
            bridge.set_cursor(output.cursor.unwrap_or_default());
        }
    }

    fn drain_text_input(&self) -> Vec<TextInputEvent> {
        match &self.web_ime {
            Some(ime) => ime.drain_events(),
            None => Vec::new(),
        }
    }
}

/// Host-supplied [`PlatformBackend`] driver with edge detection and loud
/// one-time diagnostics when an application requests an unsupported capability.
pub(crate) struct BackendDriver {
    backend: Box<dyn PlatformBackend>,
    capabilities: PlatformCapabilities,
    last_cursor: Option<CursorStyle>,
    last_ime_allowed: bool,
    last_ime_cursor_rect: Option<Rect>,
    has_applied: bool,
    warned_cursor: bool,
    warned_ime: bool,
}

impl BackendDriver {
    pub(crate) fn new(backend: Box<dyn PlatformBackend>) -> Self {
        let capabilities = backend.capabilities();
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if !capabilities.accessibility {
            tracing::warn!(
                "PlatformBackend does not report accessibility support; OS screen reader \
                 integration is disabled for this embedded surface"
            );
        }
        Self {
            backend,
            capabilities,
            last_cursor: None,
            last_ime_allowed: false,
            last_ime_cursor_rect: None,
            has_applied: false,
            warned_cursor: false,
            warned_ime: false,
        }
    }

    fn apply_platform_output(&mut self, output: &PlatformOutput) {
        let changed = !self.has_applied
            || output.cursor != self.last_cursor
            || output.ime_allowed != self.last_ime_allowed
            || output.ime_cursor_rect != self.last_ime_cursor_rect
            || output.ime_summon;
        if !changed {
            return;
        }
        self.has_applied = true;
        self.last_cursor = output.cursor;
        self.last_ime_allowed = output.ime_allowed;
        self.last_ime_cursor_rect = output.ime_cursor_rect;

        let report = self.backend.apply_platform_output(output);
        if output.cursor.is_some() && !report.cursor_applied && !self.warned_cursor {
            self.warned_cursor = true;
            tracing::warn!(
                "PlatformBackend did not apply cursor update; cursor changes will not \
                 appear on this embedded surface"
            );
        }
        if output.ime_allowed && !report.ime_applied && !self.warned_ime {
            self.warned_ime = true;
            tracing::warn!(
                "PlatformBackend does not support IME; text composition and \
                 candidate-window positioning are unavailable on this embedded surface"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::backend::{PlatformCapabilities, PlatformOutputReport};

    struct RecordingBackend {
        size: (u32, u32),
        scale: f64,
        position: Option<(i32, i32)>,
        accept_resize: bool,
        report: PlatformOutputReport,
        capabilities: PlatformCapabilities,
        redraws: Cell<u32>,
        resize_requests: RefCell<Vec<(f32, f32)>>,
        applied_outputs: Vec<PlatformOutput>,
    }

    impl RecordingBackend {
        fn full() -> Self {
            Self {
                size: (1280, 720),
                scale: 2.0,
                position: Some((100, 50)),
                accept_resize: true,
                report: PlatformOutputReport::FULL,
                capabilities: PlatformCapabilities::all().with_accessibility(false),
                redraws: Cell::new(0),
                resize_requests: RefCell::new(Vec::new()),
                applied_outputs: Vec::new(),
            }
        }
    }

    impl PlatformBackend for RecordingBackend {
        fn size(&self) -> (u32, u32) {
            self.size
        }

        fn scale_factor(&self) -> f64 {
            self.scale
        }

        fn request_redraw(&self) {
            self.redraws.set(self.redraws.get() + 1);
        }

        fn position(&self) -> Option<(i32, i32)> {
            self.position
        }

        fn request_inner_size(&self, width: f32, height: f32) -> bool {
            self.resize_requests.borrow_mut().push((width, height));
            self.accept_resize
        }

        fn apply_platform_output(&mut self, output: &PlatformOutput) -> PlatformOutputReport {
            self.applied_outputs.push(output.clone());
            self.report
        }

        fn capabilities(&self) -> PlatformCapabilities {
            self.capabilities
        }
    }

    #[test]
    fn backend_driver_forwards_redraw_origin_and_resize() {
        let driver = WindowDriver::Backend(BackendDriver::new(Box::new(RecordingBackend::full())));
        driver.request_redraw();
        driver.request_redraw();
        assert_eq!(driver.content_origin(), Some((100, 50, 1280, 720, 2.0)));
        assert!(driver.request_inner_size(900.0, 600.0));
        assert!(!driver.request_inner_size(0.0, 600.0));
        assert!(!driver.request_inner_size(f32::NAN, 600.0));
        assert_eq!(
            driver.capabilities(),
            PlatformCapabilities::all().with_accessibility(false)
        );
    }

    #[test]
    fn backend_driver_edge_detects_platform_output() {
        let mut backend_driver = BackendDriver::new(Box::new(RecordingBackend::full()));
        let pointer = PlatformOutput {
            cursor: Some(CursorStyle::Pointer),
            ime_allowed: false,
            ..Default::default()
        };
        backend_driver.apply_platform_output(&pointer);
        backend_driver.apply_platform_output(&pointer);

        let ime_on = PlatformOutput {
            cursor: Some(CursorStyle::Text),
            ime_allowed: true,
            ime_cursor_rect: Some(Rect::new(10.0, 20.0, 2.0, 16.0)),
            ..Default::default()
        };
        backend_driver.apply_platform_output(&ime_on);
        backend_driver.apply_platform_output(&ime_on);

        let ime_moved = PlatformOutput {
            ime_cursor_rect: Some(Rect::new(24.0, 20.0, 2.0, 16.0)),
            ..ime_on
        };
        backend_driver.apply_platform_output(&ime_moved);

        assert_eq!(backend_driver.last_cursor, Some(CursorStyle::Text));
        assert!(backend_driver.last_ime_allowed);
        assert_eq!(
            backend_driver.last_ime_cursor_rect,
            Some(Rect::new(24.0, 20.0, 2.0, 16.0))
        );
        assert!(!backend_driver.warned_cursor);
        assert!(!backend_driver.warned_ime);
    }

    #[test]
    fn backend_driver_flags_unsupported_cursor_and_ime_once() {
        let mut backend = RecordingBackend::full();
        backend.report = PlatformOutputReport::UNSUPPORTED;
        let mut backend_driver = BackendDriver::new(Box::new(backend));

        let output = PlatformOutput {
            cursor: Some(CursorStyle::Pointer),
            ime_allowed: true,
            ..Default::default()
        };
        backend_driver.apply_platform_output(&output);
        assert!(backend_driver.warned_cursor);
        assert!(backend_driver.warned_ime);
    }
}

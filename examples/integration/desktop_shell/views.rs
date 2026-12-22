//! Declarative `lumina` `View` + `Style` tree for `desktop_shell`.
//!
//! Uses design tokens exclusively (`TextTier`, `Radius`, `Space`) with zero
//! raw pixel font sizes and zero `lumina-ui` dependency, keeping the
//! entire scene portable between native `AppLoop` and WebGPU.
//!
//! Exposes surgical subtree builders (`build_wallpaper_periodic`,
//! `build_window_bg`, `build_window`, `build_menu_bar`, and fixed overlay
//! wrapper slots) so `main.rs` can apply O(1) `ViewTree::patch_subtree` and
//! zero-relayout `NodeTransform` updates without rebuilding the 250-row
//! Activity stream.

use std::cell::RefCell;
use std::rc::Rc;

use lumina::api::{AlignItems, JustifyContent, StyledSpan};
use lumina::backend::gradients::Gradient;
use lumina::{
    Color, CursorStyle, EventResult, FontWeight, ForeignTextureId, Overflow, Position, Radius,
    Role, Shape, Space, Style, StyleOverride, TextTier, View,
};

use crate::state::{
    DOCK_TILE_KEYS, DesktopState, GlassPreset, MENU_BAR_HEIGHT, ResizeEdge, SchemeOverride,
    SpringFeel, TITLEBAR_HEIGHT, WallpaperPreset, WindowId, WindowRect, WindowState, snap_rect,
};
use crate::theme::{DesktopTheme, wallpaper_layers, wallpaper_periodic_gradient};

/// Strongly typed actions emitted by interactive views and drained by the
/// runner after `dispatch_to_tree`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShellAction {
    /// Focus/restore window.
    Focus(WindowId),
    /// Titlebar press: start zero-relayout drag (and check double-click maximize).
    TitlebarDown {
        /// Target window.
        id: WindowId,
        /// Pointer window coordinates `[x, y]`.
        pos: [f32; 2],
    },
    /// Start 8-way edge/corner resize.
    BeginResize {
        /// Target window.
        id: WindowId,
        /// Grabbed edge or corner.
        edge: ResizeEdge,
        /// Pointer window coordinates `[x, y]`.
        pos: [f32; 2],
    },
    /// Close/hide window.
    Close(WindowId),
    /// Minimize or restore window.
    Minimize(WindowId),
    /// Toggle maximize/restore.
    Maximize(WindowId),
    /// Activate a dock tile (restore/focus/minimize).
    DockActivate(WindowId),
    /// Hover entered or left a dock tile (`0..4`).
    DockHover(Option<usize>),
    /// Open or cycle the MRU switcher HUD.
    ToggleSwitcher,
    /// Click a card inside the MRU switcher HUD.
    PickSwitcher(WindowId),
    /// Arrange windows in cascade.
    Cascade,
    /// Arrange windows in a 2+1 tiled grid.
    Tile,
    /// Reset windows to the default editorial triad.
    ResetLayout,
    /// Cycle color scheme override.
    CycleScheme,
    /// Select explicit color scheme override.
    SetScheme(SchemeOverride),
    /// Select glass material preset.
    SetGlass(GlassPreset),
    /// Select wallpaper preset.
    SetWallpaper(WallpaperPreset),
    /// Toggle ambient wallpaper drift.
    ToggleAmbientDrift,
    /// Select spring physics feel.
    SetSpringFeel(SpringFeel),
    /// Toggle Live GPU canvas play/pause.
    ToggleLiveCanvas,
    /// Toggle the Under-the-Hood Compositor HUD.
    ToggleHud,
    /// Scroll a keyed `Overflow::Scroll` container vertically by `delta_y`
    /// (`ScrollEvent::scroll_up_amount()`).
    Scroll {
        /// Key of the scroll container (`"activity-scroll"` or `"inspector-scroll"`).
        key: &'static str,
        /// Vertical scroll delta (positive = toward top, negative = toward bottom).
        delta_y: f32,
    },
    /// Cycle `DebugOverlayMode` (active under `--features debug-overlay`).
    #[cfg(feature = "debug-overlay")]
    CycleDebugOverlay,
}

/// Shared per-frame action sink drained by the host after input dispatch.
pub type ActionQueue = Rc<RefCell<Vec<ShellAction>>>;

fn emit(queue: &ActionQueue, action: ShellAction) {
    queue.borrow_mut().push(action);
}

/// Foreign GPU viewport descriptor passed into window tree builders.
#[derive(Clone, Copy, Debug)]
pub struct ForeignViewport {
    /// Registered shared-device foreign texture handle, if available.
    pub texture: Option<ForeignTextureId>,
    /// Physical backing dimensions of the foreign texture.
    pub size: (u32, u32),
}

/// Resolves the active [`DesktopTheme`] from `state`.
pub fn resolve_theme(state: &DesktopState) -> DesktopTheme {
    DesktopTheme::resolve(
        state.effective_scheme(),
        state.effective_reduced_transparency(),
        state.glass_preset,
    )
}

/// Builds the complete desktop shell `View` tree for the current `DesktopState`.
pub fn build_desktop_tree(
    state: &DesktopState,
    foreign: ForeignViewport,
    wallpaper_phase_px: f32,
    activity_scroll_y: f32,
    actions: &ActionQueue,
) -> View {
    let theme = resolve_theme(state);
    let layers = wallpaper_layers(state.wallpaper, theme.scheme);
    let (vw, vh) = state.viewport;

    // Base wallpaper gradient lives directly on `desktop-root`, eliminating one
    // full-viewport 2560×1600 overdraw pass on every full redraw.
    let mut root = View::new()
        .key("desktop-root")
        .role(Role::GenericContainer)
        .label("Lumina Desktop Shell")
        .style(
            Style::new()
                .width(vw)
                .height(vh)
                .overflow(Overflow::Hidden)
                .inline_gradient(layers.base),
        );

    // Bounded off-center radial glows + periodic architectural band (`z = 1..3`).
    // Bounding glows to their non-transparent quadrants cuts wallpaper fragment
    // overdraw without altering the visible color ramp.
    root = root
        .child(
            View::new().key("wp-glow-1").style(
                Style::new()
                    .position(Position::Absolute)
                    .left(0.0)
                    .top(0.0)
                    .width(vw * 0.78)
                    .height(vh * 0.78)
                    .z_index(1.0)
                    .inline_gradient(layers.glow_primary),
            ),
        )
        .child(
            View::new().key("wp-glow-2").style(
                Style::new()
                    .position(Position::Absolute)
                    .left(vw * 0.24)
                    .top(vh * 0.22)
                    .width(vw * 0.76)
                    .height(vh * 0.78)
                    .z_index(2.0)
                    .inline_gradient(layers.glow_secondary),
            ),
        )
        .child(build_wallpaper_periodic(state, &theme, wallpaper_phase_px));

    // Desktop windows in strict paint order (`z = 20, 30, 40`).
    for (id, z) in state.paint_order() {
        let win = state.window(id);
        if !win.should_render() || state.is_fully_occluded(id) {
            continue;
        }
        root = root.child(build_window(
            state,
            win,
            z,
            &theme,
            foreign,
            activity_scroll_y,
            actions,
        ));
    }

    // Top Menu Bar (`z = 90`), Floating Dock (`z = 92`), and fixed overlay slots
    // so surgical `patch_subtree` updates never require a full `set_root`.
    root = root
        .child(build_menu_bar(state, &theme, actions))
        .child(build_dock(state, &theme, actions))
        .child(build_dock_tooltip_slot(state, &theme))
        .child(build_snap_preview_slot(state, &theme))
        .child(build_switcher_hud_slot(state, &theme, actions))
        .child(build_compositor_hud_slot(state, &theme, actions));

    root
}

/// Builds only the periodic architectural wallpaper band (`wp-periodic`) for
/// O(1) `ViewTree::patch_subtree` updates during ambient drift.
pub fn build_wallpaper_periodic(state: &DesktopState, theme: &DesktopTheme, phase_px: f32) -> View {
    let (vw, vh) = state.viewport;
    let grad = wallpaper_periodic_gradient(state.wallpaper, theme.scheme, phase_px);
    View::new().key("wp-periodic").style(
        Style::new()
            .position(Position::Absolute)
            .left(0.0)
            .top(0.0)
            .width(vw)
            .height(vh)
            .z_index(3.0)
            .inline_gradient(grad),
    )
}

fn focus_ring_override(theme: &DesktopTheme) -> StyleOverride {
    StyleOverride::new()
        .outline(2.5, theme.focus_ring)
        .outline_offset(1.0)
}

fn bar_separator(theme: &DesktopTheme) -> View {
    View::new().style(
        Style::new()
            .width(1.0)
            .height(14.0)
            .margin_inline(2.0)
            .background(theme.divider),
    )
}

/// Builds the top Menu Bar (`desktop-menubar`, `z = 90`).
pub fn build_menu_bar(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
    let mut bar_style = Style::new()
        .position(Position::Absolute)
        .left(0.0)
        .top(0.0)
        .width(state.viewport.0)
        .height(MENU_BAR_HEIGHT)
        .z_index(90.0)
        .row()
        .align(AlignItems::Center)
        .justify(JustifyContent::SpaceBetween)
        .padding_inline(Space::Md)
        .border_bottom(1.0, theme.divider);

    if let Some(mat) = theme.menu_material() {
        bar_style = bar_style.with_material(mat);
    } else {
        bar_style = bar_style.background(theme.chrome_solid);
    }

    let focused_title = state
        .focused_window()
        .map(WindowId::title)
        .unwrap_or("Desktop");

    let emblem = View::new()
        .key("menubar-emblem")
        .style(
            Style::new()
                .width(16.0)
                .height(16.0)
                .corner_radius(Radius::Sm)
                .inline_gradient(
                    Gradient::linear(135.0)
                        .stop(theme.accent, 0.0)
                        .stop(Color::hex(0x6366F1), 1.0)
                        .build(),
                )
                .center(),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(6.0)
                    .height(6.0)
                    .shape(Shape::Ellipse)
                    .background(Color::WHITE.with_alpha(0.92)),
            ),
        );

    let left = View::new()
        .style(Style::new().row().align(AlignItems::Center).gap(Space::Sm))
        .child(emblem)
        .child(
            View::new()
                .text("Lumina")
                .text_tier(TextTier::Callout)
                .text_weight(FontWeight::SemiBold)
                .text_color(theme.text_primary),
        )
        .child(
            View::new()
                .text("·")
                .text_tier(TextTier::Callout)
                .text_color(theme.text_tertiary),
        )
        .child(
            View::new()
                .text(focused_title)
                .text_tier(TextTier::Callout)
                .text_color(theme.text_secondary),
        )
        .child(bar_separator(theme))
        .child(menu_item(
            "mb-tile",
            "Tile",
            false,
            theme,
            actions,
            ShellAction::Tile,
        ))
        .child(menu_item(
            "mb-cascade",
            "Cascade",
            false,
            theme,
            actions,
            ShellAction::Cascade,
        ))
        .child(menu_item(
            "mb-reset",
            "Reset",
            false,
            theme,
            actions,
            ShellAction::ResetLayout,
        ));

    let active = state.needs_animation();
    let pacing_status = View::new()
        .key("mb-pacing")
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .gap(Space::Sm)
                .padding_inline(Space::Sm)
                .height(22.0),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(6.0)
                    .height(6.0)
                    .shape(Shape::Ellipse)
                    .background(if active {
                        theme.status_active
                    } else {
                        theme.status_idle
                    }),
            ),
        )
        .child(
            View::new()
                .text(if active { "Active" } else { "Idle 0 Hz" })
                .text_tier(TextTier::Caption)
                .text_color(theme.text_secondary),
        );

    let scheme_label = match state.scheme_override {
        SchemeOverride::System => match theme.scheme {
            lumina::ColorScheme::Dark => "Auto · Dark",
            lumina::ColorScheme::Light => "Auto · Light",
        },
        SchemeOverride::Light => "Light",
        SchemeOverride::Dark => "Dark",
    };

    let right = View::new()
        .style(Style::new().row().align(AlignItems::Center).gap(Space::Xs))
        .child(pacing_status)
        .child(bar_separator(theme))
        .child(menu_item(
            "mb-scheme",
            scheme_label,
            false,
            theme,
            actions,
            ShellAction::CycleScheme,
        ))
        .child(menu_item(
            "mb-hud",
            "HUD",
            state.hud_open,
            theme,
            actions,
            ShellAction::ToggleHud,
        ));

    View::new()
        .key("desktop-menubar")
        .style(bar_style)
        .child(left)
        .child(right)
}

/// Quiet menu-bar item following `GlassTheme::menu_bar` and `UX_PATTERNS` toolbar
/// grammar: transparent at rest, `background_overlay` on hover/press, and subtle
/// `selection` highlight only when toggled active.
fn menu_item(
    key: &'static str,
    label: &str,
    selected: bool,
    theme: &DesktopTheme,
    actions: &ActionQueue,
    action: ShellAction,
) -> View {
    let q = Rc::clone(actions);
    let bg = if selected {
        theme.selection
    } else {
        Color::TRANSPARENT
    };
    let fg = if selected {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    let mut style = Style::new()
        .height(22.0)
        .padding_inline(Space::Md)
        .corner_radius(Radius::Md)
        .background(bg)
        .center()
        .cursor(CursorStyle::Pointer);
    if selected {
        style = style.border(1.0, theme.selection_border);
    }

    let mut label_view = View::new()
        .text(label)
        .text_tier(TextTier::Callout)
        .text_color(fg);
    if selected {
        label_view = label_view.text_weight(FontWeight::SemiBold);
    }

    View::new()
        .key(key)
        .role(Role::Button)
        .label(label)
        .a11y_checked(selected)
        .focusable(true)
        .on_click(move || emit(&q, action))
        .style(style)
        .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
        .pressed_style(StyleOverride::new().background_overlay(theme.press_overlay))
        .focused_style(focus_ring_override(theme))
        .child(label_view)
}

/// Builds the background, border, and analytical SDF drop shadow leaf (`{key}-bg`)
/// for a window. Separated from the window body so focus-elevation spring ticks
/// can `patch_subtree(id.bg_key(), ...)` in O(1) without touching the 250-row
/// Activity list or Inspector controls.
pub fn build_window_bg(state: &DesktopState, win: &WindowState, theme: &DesktopTheme) -> View {
    let focus_t = win.springs.focus.position();
    let is_focused = state.focused_window() == Some(win.id);
    let border_col = if is_focused {
        theme.border_active
    } else {
        theme.border_inactive
    };

    let mut bg_style = Style::new()
        .position(Position::Absolute)
        .left(0.0)
        .top(0.0)
        .width_percent(100.0)
        .height_percent(100.0)
        .z_index(0.0)
        .corner_radius(Radius::Xl);

    // Glass surfaces carry their own measured inner specular rim (`GlassTheme::panel`
    // uses `border_width: 0.0`); opaque windows and solid fallback take a 1px hairline.
    if win.id == WindowId::Inspector {
        if let Some(mat) = theme.inspector_material_with_shadow(focus_t) {
            bg_style = bg_style.with_material(mat);
        } else {
            let (blur, color, offset) = theme.window_shadow_params(focus_t);
            bg_style = bg_style
                .background(theme.chrome_solid)
                .border(1.0, border_col)
                .shadow(blur, color, offset);
        }
    } else {
        let (blur, color, offset) = theme.window_shadow_params(focus_t);
        bg_style = bg_style
            .background(theme.window_surface)
            .border(1.0, border_col)
            .shadow(blur, color, offset);
    }

    View::new().key(win.id.bg_key()).style(bg_style)
}

/// Builds one desktop window (`win-live-gpu`, `win-activity`, or `win-inspector`).
///
/// Uses analytical SDF shadows on `{key}-bg` instead of `Filter::DropShadow`
/// and avoids redundant outer `Overflow::Hidden` alpha-mask RTTs — keeping
/// `Activity`'s `cache_scroll_content(true)` on the fast scroll-RTT blit path
/// and letting Menu Bar & Dock reuse their cached backdrop blur slots.
pub fn build_window(
    state: &DesktopState,
    win: &WindowState,
    z: f32,
    theme: &DesktopTheme,
    foreign: ForeignViewport,
    activity_scroll_y: f32,
    actions: &ActionQueue,
) -> View {
    let rect = win.springs.current_rect();
    let is_focused = state.focused_window() == Some(win.id);

    // Scale, opacity, and active drag offset are applied via `NodeTransform`
    // in `main.rs::sync_node_transforms` so minimize/restore/drag never rebuild.
    let frame_style = Style::new()
        .position(Position::Absolute)
        .left(rect.x)
        .top(rect.y)
        .width(rect.width)
        .height(rect.height)
        .z_index(z)
        .column();

    let id = win.id;
    let q_focus = Rc::clone(actions);
    let mut window_view = View::new()
        .key(win.id.view_key())
        .label(win.id.title())
        .on_pointer_down(move |_| {
            emit(&q_focus, ShellAction::Focus(id));
            EventResult::Propagate
        })
        .style(frame_style)
        .child(build_window_bg(state, win, theme))
        .child(build_titlebar(state, win, is_focused, theme, actions));

    let body = match win.id {
        WindowId::LiveGpu => {
            build_live_gpu_body(state, rect, foreign.texture, foreign.size, theme, actions)
        }
        WindowId::Activity => build_activity_body(state, rect, theme, activity_scroll_y, actions),
        WindowId::Inspector => build_inspector_body(state, theme, actions),
    };
    window_view = window_view.child(body);

    if !win.maximized {
        window_view = attach_resize_handles(window_view, id, actions);
    }

    window_view
}

fn build_titlebar(
    state: &DesktopState,
    win: &WindowState,
    is_focused: bool,
    theme: &DesktopTheme,
    actions: &ActionQueue,
) -> View {
    let id = win.id;
    let q_drag = Rc::clone(actions);

    let close_col = if is_focused {
        theme.traffic_close
    } else {
        theme.traffic_unfocused
    };
    let min_col = if is_focused {
        theme.traffic_min
    } else {
        theme.traffic_unfocused
    };
    let max_col = if is_focused {
        theme.traffic_max
    } else {
        theme.traffic_unfocused
    };

    let traffic_dot =
        |key: String, label: &'static str, fill: Color, hover: Color, action: ShellAction| {
            let q = Rc::clone(actions);
            View::new()
                .key(key)
                .role(Role::Button)
                .label(label)
                .focusable(true)
                .on_pointer_down(|_| EventResult::Consume)
                .on_click(move || emit(&q, action))
                .style(
                    Style::new()
                        .width(12.0)
                        .height(12.0)
                        .shape(Shape::Ellipse)
                        .background(fill)
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background(hover).scale(1.10))
                .pressed_style(StyleOverride::new().scale(0.92))
                .focused_style(focus_ring_override(theme))
        };

    let controls = View::new()
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .gap(Space::Md)
                .flex_shrink(0.0),
        )
        .child(traffic_dot(
            format!("{}-close", id.view_key()),
            "Close window",
            close_col,
            theme.traffic_close,
            ShellAction::Close(id),
        ))
        .child(traffic_dot(
            format!("{}-min", id.view_key()),
            "Minimize window",
            min_col,
            theme.traffic_min,
            ShellAction::Minimize(id),
        ))
        .child(traffic_dot(
            format!("{}-max", id.view_key()),
            "Maximize window",
            max_col,
            theme.traffic_max,
            ShellAction::Maximize(id),
        ));

    let mut title_text = View::new()
        .text(id.title())
        .text_tier(TextTier::Subheading)
        .text_color(if is_focused {
            theme.text_primary
        } else {
            theme.text_secondary
        });
    if is_focused {
        title_text = title_text.text_weight(FontWeight::SemiBold);
    }

    let title_block = View::new()
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .gap(Space::Md)
                .flex_grow(1.0)
                .min_width(0.0)
                .overflow(Overflow::Hidden),
        )
        .child(title_text)
        .child(
            View::new()
                .text(id.subtitle())
                .text_tier(TextTier::Caption)
                .text_color(theme.text_tertiary),
        );

    let mut row = View::new()
        .key(format!("{}-titlebar", id.view_key()))
        .on_pointer_down(move |ev| {
            emit(
                &q_drag,
                ShellAction::TitlebarDown {
                    id,
                    pos: [ev.x, ev.y],
                },
            );
            EventResult::Consume
        })
        .style(
            Style::new()
                .width_percent(100.0)
                .height(TITLEBAR_HEIGHT)
                .z_index(1.0)
                .flex_shrink(0.0)
                .overflow(Overflow::Hidden)
                .row()
                .align(AlignItems::Center)
                .gap(Space::Md)
                .padding_inline(Space::Lg)
                .border_bottom(1.0, theme.divider)
                .cursor(CursorStyle::Grab),
        )
        .pressed_style(StyleOverride::new().cursor(CursorStyle::Grabbing))
        .child(controls)
        .child(title_block);

    if id == WindowId::LiveGpu {
        let q_play = Rc::clone(actions);
        let playing = state.live_canvas_playing;
        let mut play_style = Style::new()
            .height(22.0)
            .flex_shrink(0.0)
            .padding_inline(Space::Md)
            .corner_radius(Radius::Md)
            .background(if playing {
                theme.selection
            } else {
                theme.surface_subtle
            })
            .center()
            .cursor(CursorStyle::Pointer);
        if playing {
            play_style = play_style.border(1.0, theme.selection_border);
        } else {
            play_style = play_style.border(1.0, theme.border_inactive);
        }
        row = row.child(
            View::new()
                .key("live-gpu-play-btn")
                .role(Role::Button)
                .label(if playing {
                    "Pause Live GPU canvas"
                } else {
                    "Play Live GPU canvas"
                })
                .focusable(true)
                .on_pointer_down(|_| EventResult::Consume)
                .on_click(move || emit(&q_play, ShellAction::ToggleLiveCanvas))
                .style(play_style)
                .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
                .pressed_style(StyleOverride::new().background_overlay(theme.press_overlay))
                .focused_style(focus_ring_override(theme))
                .child(
                    View::new()
                        .text(if playing { "Pause" } else { "Play" })
                        .text_tier(TextTier::Caption)
                        .text_color(if playing {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        }),
                ),
        );
    }

    row
}

fn build_live_gpu_body(
    state: &DesktopState,
    rect: WindowRect,
    foreign_texture: Option<ForeignTextureId>,
    foreign_size: (u32, u32),
    theme: &DesktopTheme,
    actions: &ActionQueue,
) -> View {
    let inner_h = (rect.height - TITLEBAR_HEIGHT - 54.0).max(80.0);
    let mut viewport = View::new().key("live-gpu-viewport").style(
        Style::new()
            .width_percent(100.0)
            .height(inner_h)
            .flex_grow(1.0)
            .corner_radius(Radius::Md)
            .border(1.0, theme.divider)
            .background(Color::hex(0x0A1020)),
    );
    if let Some(tex_id) = foreign_texture {
        viewport = viewport.foreign_texture(tex_id);
    }

    let status_text = format!(
        "{}×{} px · {}",
        foreign_size.0,
        foreign_size.1,
        if state.live_canvas_playing {
            "zero-copy live pass"
        } else {
            "paused (0 FPS idle)"
        }
    );

    let q_toggle = Rc::clone(actions);
    let footer = View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .height(24.0)
                .flex_shrink(0.0)
                .padding_inline(Space::Sm)
                .row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween),
        )
        .child(
            View::new()
                .text(status_text)
                .text_tier(TextTier::Caption)
                .text_color(theme.text_tertiary),
        )
        .child(
            View::new()
                .key("live-gpu-space-hint")
                .role(Role::Button)
                .label("Toggle Live GPU canvas")
                .focusable(true)
                .on_click(move || emit(&q_toggle, ShellAction::ToggleLiveCanvas))
                .style(
                    Style::new()
                        .padding_vh(Space::Xs, Space::Sm)
                        .corner_radius(Radius::Sm)
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
                .pressed_style(StyleOverride::new().background_overlay(theme.press_overlay))
                .focused_style(focus_ring_override(theme))
                .child(
                    View::new()
                        .text("Space to toggle")
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_secondary),
                ),
        );

    View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .min_height(0.0)
                .overflow(Overflow::Hidden)
                .z_index(1.0)
                .column()
                .padding(Space::Md)
                .gap(Space::Sm),
        )
        .child(viewport)
        .child(footer)
}

fn build_activity_body(
    state: &DesktopState,
    rect: WindowRect,
    theme: &DesktopTheme,
    scroll_y: f32,
    actions: &ActionQueue,
) -> View {
    const ROW_H: f32 = 30.0;
    let sizing = state.is_window_sizing(WindowId::Activity);

    let header = View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .height(28.0)
                .flex_shrink(0.0)
                .row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding_inline(Space::Lg)
                .background(theme.surface_subtle)
                .border_bottom(1.0, theme.divider),
        )
        .child(
            View::new()
                .text("Subsystem · Event")
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_secondary),
        )
        .child(
            View::new()
                .text(format!("{} events", state.activity_log.len()))
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_tertiary),
        );

    let q_scroll = Rc::clone(actions);
    let mut scroll_list = View::new()
        .key("activity-scroll")
        .role(Role::List)
        .label("Compositor Activity Stream")
        .on_scroll(move |ev| {
            emit(
                &q_scroll,
                ShellAction::Scroll {
                    key: "activity-scroll",
                    delta_y: ev.scroll_up_amount(),
                },
            );
            EventResult::Consume
        })
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .min_height(0.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(!sizing)
                .padding_inline(Space::Lg)
                .padding_block(Space::Xs),
        );

    let total = state.activity_log.len();
    let (first, last) = if sizing {
        let viewport_h = (rect.height - TITLEBAR_HEIGHT - 36.0).max(ROW_H);
        let scroll_top = (-scroll_y).max(0.0);
        let start = ((scroll_top / ROW_H).floor() as usize)
            .saturating_sub(3)
            .min(total);
        let visible = (viewport_h / ROW_H).ceil() as usize + 6;
        (start, (start + visible).min(total))
    } else {
        (0, total)
    };

    if first > 0 {
        scroll_list = scroll_list.child(
            View::new().key("activity-top-spacer").style(
                Style::new()
                    .width_percent(100.0)
                    .height(first as f32 * ROW_H)
                    .flex_shrink(0.0),
            ),
        );
    }

    for entry in &state.activity_log[first..last] {
        let tag_color = theme.entry_accent(entry.accent);
        let row = View::new()
            .key(entry.row_key.clone())
            .role(Role::ListItem)
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height(ROW_H)
                    .flex_shrink(0.0)
                    .row()
                    .align(AlignItems::Center)
                    .justify(JustifyContent::SpaceBetween)
                    .gap(Space::Sm)
                    .border_bottom(1.0, theme.divider),
            )
            .child(
                View::new()
                    .text(&entry.display_line)
                    .text_tier(TextTier::Callout)
                    .text_color(theme.text_primary)
                    .text_spans([StyledSpan::color(0..entry.tag_len, tag_color)]),
            )
            .child(
                View::new()
                    .text(&entry.detail)
                    .text_tier(TextTier::Caption)
                    .text_color(theme.text_tertiary),
            );
        scroll_list = scroll_list.child(row);
    }

    if last < total {
        scroll_list = scroll_list.child(
            View::new().key("activity-bot-spacer").style(
                Style::new()
                    .width_percent(100.0)
                    .height((total - last) as f32 * ROW_H)
                    .flex_shrink(0.0),
            ),
        );
    }

    View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .min_height(0.0)
                .z_index(1.0)
                .column()
                .padding_bottom(Space::Sm),
        )
        .child(header)
        .child(scroll_list)
}

fn build_inspector_body(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
    // Section labels use `TextTier::Footnote` (the ramp's section-header role)
    // in `text_secondary`, letting the ramp supply its weight and tracking.
    let section_label = |text: &'static str| {
        View::new()
            .text(text)
            .text_tier(TextTier::Footnote)
            .text_color(theme.text_secondary)
    };

    // Segmented control geometry matching `lumina-ui/src/widgets/segmented_control.rs`
    // at `ControlSize::Small`: recessed track (`Radius::Md` = 6px, `Space::Xs` = 2px
    // inset) with concentric inner segments (`Radius::Sm` = 4px) and `selection` +
    // `selection_border` active pills so accent stays calm punctuation, not prose.
    let segment_track = |label: &'static str| {
        View::new().role(Role::Group).label(label).style(
            Style::new()
                .width_percent(100.0)
                .height(28.0)
                .row()
                .align(AlignItems::Center)
                .padding(Space::Xs)
                .gap(Space::Xs)
                .corner_radius(Radius::Md)
                .background(theme.input_surface)
                .border(1.0, theme.border_inactive),
        )
    };

    let segment_btn = |key: String, label: &'static str, active: bool, action: ShellAction| {
        let q = Rc::clone(actions);
        let mut style = Style::new()
            .flex_grow(1.0)
            .min_width(0.0)
            .height_percent(100.0)
            .corner_radius(Radius::Sm)
            .background(if active {
                theme.selection
            } else {
                Color::TRANSPARENT
            })
            .center()
            .cursor(CursorStyle::Pointer);
        if active {
            style = style.border(1.0, theme.selection_border);
        }

        let mut text = View::new()
            .text(label)
            .text_tier(TextTier::Callout)
            .text_color(if active {
                theme.text_primary
            } else {
                theme.text_secondary
            });
        if active {
            text = text.text_weight(FontWeight::SemiBold);
        }

        View::new()
            .key(key)
            .role(Role::RadioButton)
            .label(label)
            .a11y_checked(active)
            .focusable(true)
            .on_click(move || emit(&q, action))
            .style(style)
            .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
            .pressed_style(
                StyleOverride::new()
                    .background_overlay(theme.press_overlay)
                    .scale(0.98),
            )
            .focused_style(focus_ring_override(theme))
            .child(text)
    };

    // Independent boolean toggles sit as two distinct `Role::Switch` controls
    // rather than inside a mutually exclusive segmented track (`UX_PATTERNS` §4).
    let toggle_btn = |key: &'static str, label: &'static str, on: bool, action: ShellAction| {
        let q = Rc::clone(actions);
        let mut label_view = View::new()
            .text(label)
            .text_tier(TextTier::Callout)
            .text_color(if on {
                theme.text_primary
            } else {
                theme.text_secondary
            });
        if on {
            label_view = label_view.text_weight(FontWeight::SemiBold);
        }
        View::new()
            .key(key)
            .role(Role::Switch)
            .label(label)
            .a11y_checked(on)
            .focusable(true)
            .on_click(move || emit(&q, action))
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .min_width(0.0)
                    .height(28.0)
                    .row()
                    .align(AlignItems::Center)
                    .justify(JustifyContent::Center)
                    .gap(Space::Sm)
                    .corner_radius(Radius::Md)
                    .background(if on {
                        theme.selection
                    } else {
                        theme.input_surface
                    })
                    .border(
                        1.0,
                        if on {
                            theme.selection_border
                        } else {
                            theme.border_inactive
                        },
                    )
                    .cursor(CursorStyle::Pointer),
            )
            .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
            .pressed_style(
                StyleOverride::new()
                    .background_overlay(theme.press_overlay)
                    .scale(0.98),
            )
            .focused_style(focus_ring_override(theme))
            .child(
                View::new().style(
                    Style::new()
                        .width(6.0)
                        .height(6.0)
                        .shape(Shape::Ellipse)
                        .background(if on {
                            theme.status_active
                        } else {
                            theme.status_idle
                        }),
                ),
            )
            .child(label_view)
    };

    let group = |label: &'static str, control: View| {
        View::new()
            .style(
                Style::new()
                    .width_percent(100.0)
                    .flex_shrink(0.0)
                    .column()
                    .gap(Space::Sm),
            )
            .child(section_label(label))
            .child(control)
    };

    let scheme_row = segment_track("Appearance")
        .child(segment_btn(
            "insp-scheme-sys".to_string(),
            "System",
            state.scheme_override == SchemeOverride::System,
            ShellAction::SetScheme(SchemeOverride::System),
        ))
        .child(segment_btn(
            "insp-scheme-light".to_string(),
            "Light",
            state.scheme_override == SchemeOverride::Light,
            ShellAction::SetScheme(SchemeOverride::Light),
        ))
        .child(segment_btn(
            "insp-scheme-dark".to_string(),
            "Dark",
            state.scheme_override == SchemeOverride::Dark,
            ShellAction::SetScheme(SchemeOverride::Dark),
        ));

    let mut glass_row = segment_track("Glass Material");
    for preset in GlassPreset::ALL {
        glass_row = glass_row.child(segment_btn(
            format!("insp-glass-{}", preset.label()),
            preset.label(),
            state.glass_preset == preset,
            ShellAction::SetGlass(preset),
        ));
    }

    let mut wp_row = segment_track("Wallpaper");
    for preset in WallpaperPreset::ALL {
        wp_row = wp_row.child(segment_btn(
            format!("insp-wp-{}", preset.label()),
            preset.label(),
            state.wallpaper == preset,
            ShellAction::SetWallpaper(preset),
        ));
    }

    let mut spring_row = segment_track("Spring Feel");
    for feel in SpringFeel::ALL {
        spring_row = spring_row.child(segment_btn(
            format!("insp-spring-{}", feel.label()),
            feel.label(),
            state.spring_feel == feel,
            ShellAction::SetSpringFeel(feel),
        ));
    }

    let toggle_row = View::new()
        .style(Style::new().width_percent(100.0).row().gap(Space::Md))
        .child(toggle_btn(
            "insp-drift",
            if state.ambient_drift {
                "Drift: On"
            } else {
                "Drift: Off"
            },
            state.ambient_drift,
            ShellAction::ToggleAmbientDrift,
        ))
        .child(toggle_btn(
            "insp-canvas",
            if state.live_canvas_playing {
                "Live GPU: On"
            } else {
                "Live GPU: Paused"
            },
            state.live_canvas_playing,
            ShellAction::ToggleLiveCanvas,
        ));

    let hint = View::new()
        .style(Style::new().flex_shrink(0.0).padding_top(Space::Xs))
        .text("Drag titlebars · Tab switcher · O telemetry")
        .text_tier(TextTier::Footnote)
        .text_color(theme.text_tertiary);

    let q_scroll = Rc::clone(actions);
    let scroll = View::new()
        .key("inspector-scroll")
        .on_scroll(move |ev| {
            emit(
                &q_scroll,
                ShellAction::Scroll {
                    key: "inspector-scroll",
                    delta_y: ev.scroll_up_amount(),
                },
            );
            EventResult::Consume
        })
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .min_height(0.0)
                .column()
                .overflow(Overflow::Scroll)
                .padding_vh(Space::Md, Space::Lg)
                .gap(Space::Md),
        )
        .child(group("Appearance", scheme_row))
        .child(group("Glass Material", glass_row))
        .child(group("Wallpaper", wp_row))
        .child(group("Spring Feel", spring_row))
        .child(group("Motion & Power", toggle_row))
        .child(View::new().style(Style::new().flex_grow(1.0)))
        .child(hint);

    View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .min_height(0.0)
                .z_index(1.0)
                .column()
                .padding_bottom(Space::Sm),
        )
        .child(scroll)
}

fn attach_resize_handles(mut view: View, id: WindowId, actions: &ActionQueue) -> View {
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 14.0;

    let make_handle = |suffix: &'static str, edge: ResizeEdge, style: Style| {
        let q = Rc::clone(actions);
        View::new()
            .key(format!("{}-rs-{}", id.view_key(), suffix))
            .on_pointer_down(move |ev| {
                emit(
                    &q,
                    ShellAction::BeginResize {
                        id,
                        edge,
                        pos: [ev.x, ev.y],
                    },
                );
                EventResult::Consume
            })
            .style(style.z_index(2.0))
    };

    view = view
        .child(make_handle(
            "n",
            ResizeEdge::N,
            Style::new()
                .position(Position::Absolute)
                .left(CORNER)
                .right(CORNER)
                .top(0.0)
                .height(EDGE)
                .cursor(CursorStyle::NsResize),
        ))
        .child(make_handle(
            "s",
            ResizeEdge::S,
            Style::new()
                .position(Position::Absolute)
                .left(CORNER)
                .right(CORNER)
                .bottom(0.0)
                .height(EDGE)
                .cursor(CursorStyle::NsResize),
        ))
        .child(make_handle(
            "w",
            ResizeEdge::W,
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .top(CORNER)
                .bottom(CORNER)
                .width(EDGE)
                .cursor(CursorStyle::EwResize),
        ))
        .child(make_handle(
            "e",
            ResizeEdge::E,
            Style::new()
                .position(Position::Absolute)
                .right(0.0)
                .top(CORNER)
                .bottom(CORNER)
                .width(EDGE)
                .cursor(CursorStyle::EwResize),
        ))
        .child(make_handle(
            "nw",
            ResizeEdge::NW,
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .top(0.0)
                .width(CORNER)
                .height(CORNER)
                .cursor(CursorStyle::NwseResize),
        ))
        .child(make_handle(
            "ne",
            ResizeEdge::NE,
            Style::new()
                .position(Position::Absolute)
                .right(0.0)
                .top(0.0)
                .width(CORNER)
                .height(CORNER)
                .cursor(CursorStyle::NeswResize),
        ))
        .child(make_handle(
            "sw",
            ResizeEdge::SW,
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .bottom(0.0)
                .width(CORNER)
                .height(CORNER)
                .cursor(CursorStyle::NeswResize),
        ))
        .child(make_handle(
            "se",
            ResizeEdge::SE,
            Style::new()
                .position(Position::Absolute)
                .right(0.0)
                .bottom(0.0)
                .width(CORNER)
                .height(CORNER)
                .cursor(CursorStyle::NwseResize),
        ));

    view
}

fn build_dock(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
    const DOCK_W: f32 = 264.0;
    const DOCK_H: f32 = 64.0;
    let dock_x = (state.viewport.0 - DOCK_W) * 0.5;
    let dock_y = state.viewport.1 - DOCK_H - 12.0;

    let mut dock_style = Style::new()
        .position(Position::Absolute)
        .left(dock_x)
        .top(dock_y)
        .width(DOCK_W)
        .height(DOCK_H)
        .z_index(92.0)
        .row()
        .align(AlignItems::Center)
        .justify(JustifyContent::SpaceAround)
        .padding_inline(Space::Md)
        .corner_radius(Radius::Px(18.0))
        .filter(theme.chrome_shadow());

    if let Some(mat) = theme.dock_material() {
        dock_style = dock_style.with_material(mat);
    } else {
        dock_style = dock_style
            .background(theme.chrome_solid)
            .border(1.0, theme.border_active);
    }

    let items: [(&'static str, Option<WindowId>, ShellAction); 4] = [
        (
            "Live GPU",
            Some(WindowId::LiveGpu),
            ShellAction::DockActivate(WindowId::LiveGpu),
        ),
        (
            "Activity",
            Some(WindowId::Activity),
            ShellAction::DockActivate(WindowId::Activity),
        ),
        (
            "Inspector",
            Some(WindowId::Inspector),
            ShellAction::DockActivate(WindowId::Inspector),
        ),
        ("Window Switcher (Tab)", None, ShellAction::ToggleSwitcher),
    ];

    let mut dock = View::new().key("desktop-dock").style(dock_style);

    for (idx, (label, win_id, action)) in items.into_iter().enumerate() {
        let q_click = Rc::clone(actions);
        let q_enter = Rc::clone(actions);
        let q_leave = Rc::clone(actions);

        let is_open = win_id.is_some_and(|id| state.window(id).is_open());
        let is_focused = win_id.is_some_and(|id| state.focused_window() == Some(id));

        let icon = build_dock_icon(idx);
        let dot_color = if is_focused {
            theme.accent
        } else if is_open {
            theme.text_tertiary
        } else {
            Color::TRANSPARENT
        };

        // Hover lift and scale are driven via `NodeTransform` on `DOCK_TILE_KEYS[idx]`
        // so dock hover springs never trigger a ViewTree rebuild or layout pass.
        let tile = View::new()
            .key(DOCK_TILE_KEYS[idx])
            .role(Role::Button)
            .label(label)
            .focusable(true)
            .on_click(move || emit(&q_click, action))
            .on_mouse_enter(move |_| {
                emit(&q_enter, ShellAction::DockHover(Some(idx)));
                EventResult::Propagate
            })
            .on_mouse_leave(move |_| {
                emit(&q_leave, ShellAction::DockHover(None));
                EventResult::Propagate
            })
            .style(
                Style::new()
                    .width(48.0)
                    .height(52.0)
                    .column()
                    .align(AlignItems::Center)
                    .justify(JustifyContent::Center)
                    .gap(Space::Xs)
                    .corner_radius(Radius::Lg)
                    .cursor(CursorStyle::Pointer),
            )
            .pressed_style(StyleOverride::new().scale(0.94))
            .focused_style(focus_ring_override(theme))
            .child(icon)
            .child(
                View::new().style(
                    Style::new()
                        .width(4.0)
                        .height(4.0)
                        .shape(Shape::Ellipse)
                        .background(dot_color),
                ),
            );
        dock = dock.child(tile);
    }

    dock
}

/// Procedural SDF dock icons (zero external bitmap assets).
///
/// Uses `Radius::Lg` (10px), concentric with the floating dock's `18px` radius
/// and `Space::Md` (8px) inset, with a subtle inner specular hairline.
fn build_dock_icon(index: usize) -> View {
    let icon_rim = Color::WHITE.with_alpha(0.22);
    match index {
        0 => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Lg)
                    .border(1.0, icon_rim)
                    .inline_gradient(
                        Gradient::linear(135.0)
                            .stop(Color::hex(0x0EA5E9), 0.0)
                            .stop(Color::hex(0x2563EB), 1.0)
                            .build(),
                    )
                    .center(),
            )
            .child(
                View::new()
                    .style(
                        Style::new()
                            .width(24.0)
                            .height(24.0)
                            .shape(Shape::arc(0.35, 5.2, 0.58, 0.92))
                            .background(Color::WHITE.with_alpha(0.92))
                            .center(),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .width(7.0)
                                .height(7.0)
                                .shape(Shape::Ellipse)
                                .background(Color::hex(0xA5F3FC)),
                        ),
                    ),
            ),
        1 => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Lg)
                    .border(1.0, icon_rim)
                    .inline_gradient(
                        Gradient::linear(135.0)
                            .stop(Color::hex(0x10B981), 0.0)
                            .stop(Color::hex(0x047857), 1.0)
                            .build(),
                    )
                    .row()
                    .align(AlignItems::End)
                    .justify(JustifyContent::Center)
                    .gap(Space::Xs)
                    .padding_bottom(Space::Sm),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(5.0)
                        .height(10.0)
                        .corner_radius(Radius::Sm)
                        .background(Color::WHITE.with_alpha(0.75)),
                ),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(5.0)
                        .height(20.0)
                        .corner_radius(Radius::Sm)
                        .background(Color::WHITE.with_alpha(0.96)),
                ),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(5.0)
                        .height(14.0)
                        .corner_radius(Radius::Sm)
                        .background(Color::WHITE.with_alpha(0.85)),
                ),
            ),
        2 => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Lg)
                    .border(1.0, icon_rim)
                    .inline_gradient(
                        Gradient::linear(135.0)
                            .stop(Color::hex(0x8B5CF6), 0.0)
                            .stop(Color::hex(0xEC4899), 1.0)
                            .build(),
                    )
                    .center(),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(18.0)
                        .height(18.0)
                        .corner_radius(Radius::Sm)
                        .border(2.0, Color::WHITE.with_alpha(0.92))
                        .background(Color::WHITE.with_alpha(0.24)),
                ),
            ),
        _ => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Lg)
                    .border(1.0, icon_rim)
                    .inline_gradient(
                        Gradient::linear(135.0)
                            .stop(Color::hex(0xF59E0B), 0.0)
                            .stop(Color::hex(0xEA580C), 1.0)
                            .build(),
                    ),
            )
            .child(
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(13.0)
                        .top(15.0)
                        .width(17.0)
                        .height(13.0)
                        .corner_radius(Radius::Sm)
                        .background(Color::WHITE.with_alpha(0.55)),
                ),
            )
            .child(
                View::new().style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(9.0)
                        .top(11.0)
                        .width(17.0)
                        .height(13.0)
                        .corner_radius(Radius::Sm)
                        .background(Color::WHITE.with_alpha(0.95)),
                ),
            ),
    }
}

/// Fixed wrapper slot (`dock-tooltip-slot`) for O(1) `patch_subtree` tooltip updates.
///
/// Matches `GlassTheme::tooltip_theme`: auto-sized capsule (`padding_vh(5, 14)`,
/// `Radius::Full`, `border_width: 0.0` over `GlassVariant::Tooltip`).
pub fn build_dock_tooltip_slot(state: &DesktopState, theme: &DesktopTheme) -> View {
    let mut slot = View::new().key("dock-tooltip-slot").style(
        Style::new()
            .position(Position::Absolute)
            .left(0.0)
            .top(0.0)
            .z_index(94.0),
    );
    if let Some(idx) = state.hovered_dock {
        let label = match idx {
            0 => "Live GPU",
            1 => "Activity",
            2 => "Inspector",
            _ => "Switcher (Tab)",
        };

        const DOCK_W: f32 = 264.0;
        const ANCHOR_W: f32 = 160.0;
        let dock_x = (state.viewport.0 - DOCK_W) * 0.5;
        let item_cx = dock_x + 28.0 + idx as f32 * 60.0 + 14.0;
        let anchor_x = (item_cx - ANCHOR_W * 0.5).clamp(12.0, state.viewport.0 - ANCHOR_W - 12.0);
        let tip_y = state.viewport.1 - 110.0;

        let mut pill_style = Style::new()
            .padding_vh(Space::Px(5.0), Space::Px(14.0))
            .corner_radius(Radius::Full)
            .center();

        if let Some(mat) = theme.tooltip_material() {
            pill_style = pill_style.with_material(mat);
        } else {
            pill_style = pill_style
                .background(theme.chrome_solid)
                .border(1.0, theme.border_inactive);
        }

        slot = slot.child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(anchor_x)
                        .top(tip_y)
                        .width(ANCHOR_W)
                        .row()
                        .justify(JustifyContent::Center),
                )
                .child(
                    View::new().key("dock-tooltip").style(pill_style).child(
                        View::new()
                            .text(label)
                            .text_tier(TextTier::Caption)
                            .text_color(theme.text_primary),
                    ),
                ),
        );
    }
    slot
}

/// Fixed wrapper slot (`snap-preview-slot`) for O(1) `patch_subtree` snap-ghost updates.
pub fn build_snap_preview_slot(state: &DesktopState, theme: &DesktopTheme) -> View {
    let mut slot = View::new().key("snap-preview-slot").style(
        Style::new()
            .position(Position::Absolute)
            .left(0.0)
            .top(0.0)
            .z_index(95.0),
    );
    if let Some(zone) = state.snap_preview {
        let r = snap_rect(zone, state.viewport);
        slot = slot.child(
            View::new()
                .key("snap-preview")
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(r.x)
                        .top(r.y)
                        .width(r.width)
                        .height(r.height)
                        .corner_radius(Radius::Xl)
                        .background(theme.snap_fill())
                        .border(1.5, theme.selection_border)
                        .center(),
                )
                .child(
                    View::new()
                        .style(
                            Style::new()
                                .padding_inline(Space::Md)
                                .padding_block(Space::Sm)
                                .corner_radius(Radius::Full)
                                .background(theme.chrome_solid)
                                .border(1.0, theme.border_active),
                        )
                        .child(
                            View::new()
                                .text(zone.label())
                                .text_tier(TextTier::Subheading)
                                .text_weight(FontWeight::SemiBold)
                                .text_color(theme.text_primary),
                        ),
                ),
        );
    }
    slot
}

/// Fixed wrapper slot (`switcher-hud-slot`) for O(1) `patch_subtree` MRU switcher updates.
pub fn build_switcher_hud_slot(
    state: &DesktopState,
    theme: &DesktopTheme,
    actions: &ActionQueue,
) -> View {
    let mut slot = View::new().key("switcher-hud-slot").style(
        Style::new()
            .position(Position::Absolute)
            .left(0.0)
            .top(0.0)
            .z_index(110.0),
    );
    if !(state.switcher_open || state.switcher_spring.position() > 0.02) {
        return slot;
    }

    const HUD_W: f32 = 520.0;
    const HUD_H: f32 = 164.0;
    let x = (state.viewport.0 - HUD_W) * 0.5;
    let y = (state.viewport.1 - HUD_H) * 0.5 - 16.0;

    let mut style = Style::new()
        .position(Position::Absolute)
        .left(x)
        .top(y)
        .width(HUD_W)
        .height(HUD_H)
        .column()
        .padding(Space::Md)
        .gap(Space::Md)
        .corner_radius(Radius::Xl)
        .filter(theme.chrome_shadow());

    if let Some(mat) = theme.menu_material() {
        style = style.with_material(mat);
    } else {
        style = style
            .background(theme.chrome_solid)
            .border(1.0, theme.border_active);
    }

    let mut cards = View::new().style(
        Style::new()
            .width_percent(100.0)
            .flex_grow(1.0)
            .row()
            .gap(Space::Md),
    );

    for (idx, &id) in state.mru.iter().enumerate() {
        let selected = idx == state.switcher_index;
        let win = state.window(id);
        let status = if win.closed {
            "Closed"
        } else if win.minimized {
            "Minimized"
        } else if win.maximized {
            "Maximized"
        } else if state.focused_window() == Some(id) {
            "Active"
        } else {
            "Open"
        };
        let q = Rc::clone(actions);
        cards = cards.child(
            View::new()
                .key(format!("switcher-{}", id.view_key()))
                .role(Role::Button)
                .label(id.title())
                .a11y_checked(selected)
                .focusable(true)
                .on_click(move || emit(&q, ShellAction::PickSwitcher(id)))
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .column()
                        .align(AlignItems::Center)
                        .justify(JustifyContent::Center)
                        .gap(Space::Xs)
                        .padding(Space::Sm)
                        .corner_radius(Radius::Md)
                        .background(if selected {
                            theme.selection
                        } else {
                            theme.surface_subtle
                        })
                        .border(
                            1.0,
                            if selected {
                                theme.selection_border
                            } else {
                                theme.divider
                            },
                        )
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
                .pressed_style(StyleOverride::new().background_overlay(theme.press_overlay))
                .focused_style(focus_ring_override(theme))
                .child(build_dock_icon(id.index()))
                .child(
                    View::new()
                        .text(id.title())
                        .text_tier(TextTier::Control)
                        .text_weight(if selected {
                            FontWeight::SemiBold
                        } else {
                            FontWeight::Medium
                        })
                        .text_color(theme.text_primary),
                )
                .child(
                    View::new()
                        .text(status)
                        .text_tier(TextTier::Footnote)
                        .text_color(theme.text_tertiary),
                ),
        );
    }

    slot = slot.child(
        View::new()
            .key("switcher-hud")
            .style(style)
            .child(cards)
            .child(
                View::new()
                    .text("Tab: next window · Enter or Click: focus · Esc: dismiss")
                    .text_tier(TextTier::Footnote)
                    .text_color(theme.text_tertiary),
            ),
    );
    slot
}

/// Fixed wrapper slot (`compositor-hud-slot`) for O(1) `patch_subtree` HUD updates.
pub fn build_compositor_hud_slot(
    state: &DesktopState,
    theme: &DesktopTheme,
    actions: &ActionQueue,
) -> View {
    let mut slot = View::new().key("compositor-hud-slot").style(
        Style::new()
            .position(Position::Absolute)
            .left(0.0)
            .top(0.0)
            .z_index(120.0),
    );
    if !state.hud_open {
        return slot;
    }

    const HUD_W: f32 = 252.0;
    let x = (state.viewport.0 - HUD_W - 14.0).max(12.0);
    let y = MENU_BAR_HEIGHT + 14.0;

    let mut style = Style::new()
        .position(Position::Absolute)
        .left(x)
        .top(y)
        .width(HUD_W)
        .column()
        .padding(Space::Lg)
        .gap(Space::Sm)
        .corner_radius(Radius::Xl)
        .filter(theme.chrome_shadow());

    if let Some(mat) = theme.menu_material() {
        style = style.with_material(mat);
    } else {
        style = style
            .background(theme.chrome_solid)
            .border(1.0, theme.border_active);
    }

    let kv = |k: &'static str, v: String| {
        View::new()
            .style(
                Style::new()
                    .width_percent(100.0)
                    .row()
                    .justify(JustifyContent::SpaceBetween),
            )
            .child(
                View::new()
                    .text(k)
                    .text_tier(TextTier::Caption)
                    .text_color(theme.text_tertiary),
            )
            .child(
                View::new()
                    .text(v)
                    .text_tier(TextTier::Caption)
                    .text_weight(FontWeight::Medium)
                    .text_color(theme.text_primary),
            )
    };

    let open_count = WindowId::ALL
        .into_iter()
        .filter(|&id| state.window(id).is_open())
        .count();
    let occluded = state.occluded_count();

    #[cfg_attr(not(feature = "debug-overlay"), allow(unused_mut))]
    let mut hud = View::new()
        .key("compositor-hud")
        .style(style)
        .child(
            View::new()
                .text("Compositor Telemetry")
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_secondary),
        )
        .child(kv(
            "Damage",
            format!(
                "{:.1}% ({} rects)",
                state.last_damage_percent, state.last_damage_rects
            ),
        ))
        .child(kv(
            "Frame dt",
            if state.needs_animation() {
                format!("{:.2} ms", state.smoothed_frame_ms)
            } else {
                "Idle (Wait)".to_string()
            },
        ))
        .child(kv(
            "Windows",
            format!("{open_count} open · {occluded} occluded"),
        ))
        .child(kv(
            "Drag path",
            if matches!(
                state.active_drag,
                Some(crate::state::ActiveDrag::Move { .. })
            ) {
                "Zero-layout drag".to_string()
            } else {
                "Ready".to_string()
            },
        ));

    #[cfg(feature = "debug-overlay")]
    {
        let q = Rc::clone(actions);
        hud = hud.child(
            View::new()
                .key("hud-debug-overlay")
                .role(Role::Button)
                .label("Cycle GPU Debug Overlay")
                .focusable(true)
                .on_click(move || emit(&q, ShellAction::CycleDebugOverlay))
                .style(
                    Style::new()
                        .width_percent(100.0)
                        .height(26.0)
                        .margin_top(4.0)
                        .corner_radius(Radius::Md)
                        .background(theme.surface_subtle)
                        .border(1.0, theme.border_inactive)
                        .center()
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background_overlay(theme.hover_overlay))
                .pressed_style(StyleOverride::new().background_overlay(theme.press_overlay))
                .focused_style(focus_ring_override(theme))
                .child(
                    View::new()
                        .text(format!("Shader Overlay (G): {}", state.debug_overlay_label))
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_primary),
                ),
        );
    }

    #[cfg(not(feature = "debug-overlay"))]
    let _ = actions;

    slot = slot.child(hud);
    slot
}

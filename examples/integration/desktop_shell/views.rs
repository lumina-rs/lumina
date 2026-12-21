//! Declarative `lumina` `View` + `Style` tree for `desktop_shell`.
//!
//! Uses design tokens exclusively (`TextTier`, `Radius`, `Space`) with zero
//! raw pixel font sizes and zero `lumina-ui` dependency, keeping the
//! entire scene portable between native `AppLoop` and WebGPU.

use std::cell::RefCell;
use std::rc::Rc;

use lumina::api::{AlignItems, JustifyContent, StyledSpan};
use lumina::backend::gradients::Gradient;
use lumina::{
    Color, ColorScheme, CursorStyle, EventResult, FontWeight, ForeignTextureId, Overflow, Position,
    Radius, Role, Shape, Space, Style, StyleOverride, TextTier, View,
};

use crate::state::{
    DesktopState, GlassPreset, MENU_BAR_HEIGHT, ResizeEdge, SchemeOverride, SpringFeel,
    TITLEBAR_HEIGHT, WallpaperPreset, WindowId, WindowRect, WindowState, snap_rect,
};
use crate::theme::{DesktopTheme, wallpaper_layers};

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
    /// Cycle `DebugOverlayMode` (active under `--features debug-overlay`).
    #[cfg(feature = "debug-overlay")]
    CycleDebugOverlay,
}

/// Shared per-frame action sink drained by the host after input dispatch.
pub type ActionQueue = Rc<RefCell<Vec<ShellAction>>>;

/// Emits a `ShellAction` into `queue`.
fn emit(queue: &ActionQueue, action: ShellAction) {
    queue.borrow_mut().push(action);
}

/// Builds the complete desktop shell `View` tree for the current `DesktopState`.
pub fn build_desktop_tree(
    state: &DesktopState,
    foreign_texture: Option<ForeignTextureId>,
    foreign_size: (u32, u32),
    wallpaper_phase_px: f32,
    actions: &ActionQueue,
) -> View {
    let scheme = state.effective_scheme();
    let theme = DesktopTheme::resolve(
        scheme,
        state.effective_reduced_transparency(),
        state.glass_preset,
    );
    let (vw, vh) = state.viewport;

    let mut root = View::new()
        .key("desktop-root")
        .role(Role::GenericContainer)
        .label("Lumina Desktop Shell")
        .style(
            Style::new()
                .width(vw)
                .height(vh)
                .overflow(Overflow::Hidden)
                .background(match scheme {
                    ColorScheme::Dark => Color::hex(0x0B1020),
                    ColorScheme::Light => Color::hex(0xE2EAF6),
                }),
        );

    // 1. Procedural multi-layer wallpaper (`z = 0..3`).
    root = attach_wallpaper(root, state, &theme, wallpaper_phase_px);

    // 2. Desktop windows in strict paint order (`z = 20, 30, 40`).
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
            foreign_texture,
            foreign_size,
            actions,
        ));
    }

    // 3. Top Menu Bar (`z = 90`).
    root = root.child(build_menu_bar(state, &theme, actions));

    // 4. Floating Dock (`z = 92`) + hover tooltip (`z = 94`).
    root = root.child(build_dock(state, &theme, actions));
    if let Some(tooltip) = build_dock_tooltip(state, &theme) {
        root = root.child(tooltip);
    }

    // 5. Snap-zone ghost preview (`z = 95`).
    if let Some(snap_view) = build_snap_preview(state, &theme) {
        root = root.child(snap_view);
    }

    // 6. MRU Window Switcher HUD (`z = 110`).
    if state.switcher_open || state.switcher_spring.position() > 0.02 {
        root = root.child(build_switcher_hud(state, &theme, actions));
    }

    // 7. Under-the-Hood Compositor HUD (`z = 120`).
    if state.hud_open {
        root = root.child(build_compositor_hud(state, &theme, actions));
    }

    root
}

fn attach_wallpaper(
    mut root: View,
    state: &DesktopState,
    theme: &DesktopTheme,
    phase_px: f32,
) -> View {
    let layers = wallpaper_layers(state.wallpaper, theme.scheme, phase_px);
    let (vw, vh) = state.viewport;

    let layer_view = |key: &'static str, z: f32, grad| {
        View::new().key(key).style(
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .top(0.0)
                .width(vw)
                .height(vh)
                .z_index(z)
                .inline_gradient(grad),
        )
    };

    root = root
        .child(layer_view("wp-base", 0.0, layers.base))
        .child(layer_view("wp-glow-1", 1.0, layers.glow_primary))
        .child(layer_view("wp-glow-2", 2.0, layers.glow_secondary))
        .child(layer_view("wp-periodic", 3.0, layers.periodic_band));
    root
}

fn build_menu_bar(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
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

    // Left cluster: procedural Lumina emblem, active window title, layout actions.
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
                        .stop(Color::hex(0xA78BFA), 1.0)
                        .build(),
                )
                .center(),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(7.0)
                    .height(7.0)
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
                .text_color(theme.text_muted),
        )
        .child(
            View::new()
                .text(focused_title)
                .text_tier(TextTier::Callout)
                .text_weight(FontWeight::Medium)
                .text_color(theme.text_secondary),
        )
        .child(View::new().style(Style::new().width(8.0).height(1.0)))
        .child(menu_chip(
            "mb-tile",
            "Tile",
            false,
            theme,
            actions,
            ShellAction::Tile,
        ))
        .child(menu_chip(
            "mb-cascade",
            "Cascade",
            false,
            theme,
            actions,
            ShellAction::Cascade,
        ))
        .child(menu_chip(
            "mb-reset",
            "Reset",
            false,
            theme,
            actions,
            ShellAction::ResetLayout,
        ));

    // Right cluster: live frame-pacing status dot, scheme toggle, HUD button.
    let active = state.needs_animation();
    let pacing_pill = View::new()
        .key("mb-pacing")
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .gap(Space::Xs)
                .padding_inline(Space::Sm)
                .height(22.0)
                .corner_radius(Radius::Full)
                .background(theme.chip_bg),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(7.0)
                    .height(7.0)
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
            ColorScheme::Dark => "Auto · Dark",
            ColorScheme::Light => "Auto · Light",
        },
        SchemeOverride::Light => "Light",
        SchemeOverride::Dark => "Dark",
    };

    let right = View::new()
        .style(Style::new().row().align(AlignItems::Center).gap(Space::Sm))
        .child(pacing_pill)
        .child(menu_chip(
            "mb-scheme",
            scheme_label,
            false,
            theme,
            actions,
            ShellAction::CycleScheme,
        ))
        .child(menu_chip(
            "mb-hud",
            "HUD (O)",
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

fn menu_chip(
    key: &'static str,
    label: &str,
    selected: bool,
    theme: &DesktopTheme,
    actions: &ActionQueue,
    action: ShellAction,
) -> View {
    let q = Rc::clone(actions);
    let bg = if selected {
        theme.accent_soft
    } else {
        theme.chip_bg
    };
    let fg = if selected {
        theme.accent
    } else {
        theme.text_secondary
    };
    View::new()
        .key(key)
        .role(Role::Button)
        .label(label)
        .on_click(move || emit(&q, action))
        .style(
            Style::new()
                .height(22.0)
                .padding_inline(Space::Sm)
                .corner_radius(Radius::Full)
                .background(bg)
                .center()
                .cursor(CursorStyle::Pointer),
        )
        .hover_style(StyleOverride::new().background(theme.chip_hover))
        .pressed_style(StyleOverride::new().background(theme.chip_pressed))
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Caption)
                .text_weight(if selected {
                    FontWeight::SemiBold
                } else {
                    FontWeight::Medium
                })
                .text_color(fg),
        )
}

fn build_window(
    state: &DesktopState,
    win: &WindowState,
    z: f32,
    theme: &DesktopTheme,
    foreign_texture: Option<ForeignTextureId>,
    foreign_size: (u32, u32),
    actions: &ActionQueue,
) -> View {
    let rect = win.springs.current_rect();
    let focus_t = win.springs.focus.position();
    let is_focused = state.focused_window() == Some(win.id);
    let border_col = if is_focused {
        theme.border_active
    } else {
        theme.border_inactive
    };

    let mut frame_style = Style::new()
        .position(Position::Absolute)
        .left(rect.x)
        .top(rect.y)
        .width(rect.width)
        .height(rect.height)
        .z_index(z)
        .column()
        .overflow(Overflow::Hidden)
        .corner_radius(Radius::Lg)
        .border(1.0, border_col)
        .subtree_scale(win.springs.scale.position())
        .opacity(win.springs.opacity.position())
        .filter(theme.window_shadow(focus_t));

    if win.id == WindowId::Inspector {
        if let Some(mat) = theme.inspector_material() {
            frame_style = frame_style.with_material(mat);
        } else {
            frame_style = frame_style.background(theme.chrome_solid);
        }
    } else {
        frame_style = frame_style.background(theme.window_surface);
    }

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
        .child(build_titlebar(state, win, is_focused, theme, actions));

    // Window body content.
    let body = match win.id {
        WindowId::LiveGpu => {
            build_live_gpu_body(state, rect, foreign_texture, foreign_size, theme, actions)
        }
        WindowId::Activity => build_activity_body(state, theme),
        WindowId::Inspector => build_inspector_body(state, theme, actions),
    };
    window_view = window_view.child(body);

    // 8-way edge/corner resize strips when floating.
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
                .on_pointer_down(move |_| {
                    emit(&q, action);
                    EventResult::Consume
                })
                .style(
                    Style::new()
                        .width(12.0)
                        .height(12.0)
                        .shape(Shape::Ellipse)
                        .background(fill)
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background(hover).scale(1.12))
                .pressed_style(StyleOverride::new().scale(0.92))
        };

    let controls = View::new()
        .style(Style::new().row().align(AlignItems::Center).gap(Space::Sm))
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

    let title_block = View::new()
        .style(
            Style::new()
                .row()
                .align(AlignItems::Center)
                .gap(Space::Sm)
                .flex_grow(1.0),
        )
        .child(
            View::new()
                .text(id.title())
                .text_tier(TextTier::Subheading)
                .text_weight(FontWeight::SemiBold)
                .text_color(if is_focused {
                    theme.text_primary
                } else {
                    theme.text_secondary
                }),
        )
        .child(
            View::new()
                .text(id.subtitle())
                .text_tier(TextTier::Caption)
                .text_color(theme.text_muted),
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
                .flex_shrink(0.0)
                .row()
                .align(AlignItems::Center)
                .gap(Space::Md)
                .padding_inline(Space::Md)
                .border_bottom(1.0, theme.divider)
                .cursor(CursorStyle::Grab),
        )
        .child(controls)
        .child(title_block);

    if id == WindowId::LiveGpu {
        let q_play = Rc::clone(actions);
        let playing = state.live_canvas_playing;
        row = row.child(
            View::new()
                .key("live-gpu-play-btn")
                .role(Role::Button)
                .label(if playing {
                    "Pause Live GPU canvas"
                } else {
                    "Play Live GPU canvas"
                })
                .on_pointer_down(move |_| {
                    emit(&q_play, ShellAction::ToggleLiveCanvas);
                    EventResult::Consume
                })
                .style(
                    Style::new()
                        .height(22.0)
                        .padding_inline(Space::Sm)
                        .corner_radius(Radius::Full)
                        .background(if playing {
                            theme.accent_soft
                        } else {
                            theme.chip_bg
                        })
                        .center()
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background(theme.chip_hover))
                .child(
                    View::new()
                        .text(if playing { "Pause" } else { "Play" })
                        .text_tier(TextTier::Caption)
                        .text_weight(FontWeight::SemiBold)
                        .text_color(if playing {
                            theme.accent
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
                .height(26.0)
                .flex_shrink(0.0)
                .row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween),
        )
        .child(
            View::new()
                .text(status_text)
                .text_tier(TextTier::Caption)
                .text_color(theme.text_muted),
        )
        .child(
            View::new()
                .key("live-gpu-space-hint")
                .on_click(move || emit(&q_toggle, ShellAction::ToggleLiveCanvas))
                .style(Style::new().cursor(CursorStyle::Pointer))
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
                .column()
                .padding(Space::Md)
                .gap(Space::Sm),
        )
        .child(viewport)
        .child(footer)
}

fn build_activity_body(state: &DesktopState, theme: &DesktopTheme) -> View {
    let header = View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .height(28.0)
                .flex_shrink(0.0)
                .row()
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceBetween)
                .padding_inline(Space::Md)
                .background(theme.surface_subtle)
                .border_bottom(1.0, theme.divider),
        )
        .child(
            View::new()
                .text("SUBSYSTEM · COMPOSITOR EVENT")
                .text_tier(TextTier::Caption)
                .text_weight(FontWeight::SemiBold)
                .text_color(theme.text_muted),
        )
        .child(
            View::new()
                .text(format!("{} rows", state.activity_log.len()))
                .text_tier(TextTier::Caption)
                .text_color(theme.text_muted),
        );

    let mut scroll_list = View::new()
        .key("activity-scroll")
        .role(Role::List)
        .label("Compositor Activity Stream")
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
                .padding_inline(Space::Md)
                .padding_block(Space::Xs),
        );

    for entry in &state.activity_log {
        let tag_color = theme.entry_accent(entry.accent);
        let line = format!("{:<5}  {}", entry.tag, entry.message);
        let tag_len = entry.tag.len().min(line.len());

        let row = View::new()
            .key(format!("act-{}", entry.seq))
            .role(Role::ListItem)
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height(30.0)
                    .flex_shrink(0.0)
                    .row()
                    .align(AlignItems::Center)
                    .justify(JustifyContent::SpaceBetween)
                    .gap(Space::Sm)
                    .border_bottom(1.0, theme.divider),
            )
            .child(
                View::new()
                    .text(line)
                    .text_tier(TextTier::Callout)
                    .text_color(theme.text_primary)
                    .text_spans([StyledSpan::color(0..tag_len, tag_color)]),
            )
            .child(
                View::new()
                    .text(&entry.detail)
                    .text_tier(TextTier::Caption)
                    .text_color(theme.text_muted),
            );
        scroll_list = scroll_list.child(row);
    }

    View::new()
        .style(Style::new().width_percent(100.0).flex_grow(1.0).column())
        .child(header)
        .child(scroll_list)
}

fn build_inspector_body(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
    let section_label = |text: &'static str| {
        View::new()
            .text(text)
            .text_tier(TextTier::Caption)
            .text_weight(FontWeight::SemiBold)
            .text_color(theme.text_secondary)
    };

    let segment_track = || {
        Style::new()
            .width_percent(100.0)
            .row()
            .padding(Space::Px(3.0))
            .gap(Space::Xs)
            .corner_radius(Radius::Md)
            .background(theme.chip_bg)
            .border(1.0, theme.divider)
    };

    let segment_btn = |key: String, label: &'static str, active: bool, action: ShellAction| {
        let q = Rc::clone(actions);
        let bg = if active {
            theme.accent
        } else {
            Color::TRANSPARENT
        };
        let fg = if active {
            theme.on_accent
        } else {
            theme.text_primary
        };
        View::new()
            .key(key)
            .role(Role::Button)
            .label(label)
            .on_click(move || emit(&q, action))
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .height(26.0)
                    .corner_radius(Radius::Sm)
                    .background(bg)
                    .center()
                    .cursor(CursorStyle::Pointer),
            )
            .hover_style(StyleOverride::new().background(if active {
                theme.accent
            } else {
                theme.chip_hover
            }))
            .pressed_style(StyleOverride::new().scale(0.97))
            .child(
                View::new()
                    .text(label)
                    .text_tier(TextTier::Control)
                    .text_weight(if active {
                        FontWeight::SemiBold
                    } else {
                        FontWeight::Medium
                    })
                    .text_color(fg),
            )
    };

    let group = |label: &'static str, control: View| {
        View::new()
            .style(Style::new().width_percent(100.0).column().gap(Space::Xs))
            .child(section_label(label))
            .child(control)
    };

    // 1. Color scheme segmented control.
    let scheme_row = View::new()
        .style(segment_track())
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

    // 2. Glass material preset segmented control.
    let mut glass_row = View::new().style(segment_track());
    for preset in GlassPreset::ALL {
        glass_row = glass_row.child(segment_btn(
            format!("insp-glass-{}", preset.label()),
            preset.label(),
            state.glass_preset == preset,
            ShellAction::SetGlass(preset),
        ));
    }

    // 3. Wallpaper preset segmented control.
    let mut wp_row = View::new().style(segment_track());
    for preset in WallpaperPreset::ALL {
        wp_row = wp_row.child(segment_btn(
            format!("insp-wp-{}", preset.label()),
            preset.label(),
            state.wallpaper == preset,
            ShellAction::SetWallpaper(preset),
        ));
    }

    // 4. Spring feel segmented control.
    let mut spring_row = View::new().style(segment_track());
    for feel in SpringFeel::ALL {
        spring_row = spring_row.child(segment_btn(
            format!("insp-spring-{}", feel.label()),
            feel.label(),
            state.spring_feel == feel,
            ShellAction::SetSpringFeel(feel),
        ));
    }

    // 5. Toggle row: Ambient Drift & Live GPU Canvas.
    let toggle_row = View::new()
        .style(segment_track())
        .child(segment_btn(
            "insp-drift".to_string(),
            if state.ambient_drift {
                "Drift: On"
            } else {
                "Drift: Off"
            },
            state.ambient_drift,
            ShellAction::ToggleAmbientDrift,
        ))
        .child(segment_btn(
            "insp-canvas".to_string(),
            if state.live_canvas_playing {
                "GPU: Playing"
            } else {
                "GPU: Paused"
            },
            state.live_canvas_playing,
            ShellAction::ToggleLiveCanvas,
        ));

    let hint = View::new()
        .text("Drag titlebars (NodeTransform) · Tab switcher · O telemetry HUD")
        .text_tier(TextTier::Caption)
        .text_color(theme.text_muted);

    View::new()
        .style(
            Style::new()
                .width_percent(100.0)
                .flex_grow(1.0)
                .column()
                .padding(Space::Md)
                .gap(Space::Sm),
        )
        .child(group("COLOR SCHEME", scheme_row))
        .child(group("GLASS MATERIAL", glass_row))
        .child(group("WALLPAPER · GRADIENT::PERIOD_PX", wp_row))
        .child(group("SPRING PHYSICS", spring_row))
        .child(group("MOTION & IDLE POWER", toggle_row))
        .child(View::new().style(Style::new().flex_grow(1.0)))
        .child(hint)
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
            .style(style)
    };

    // Four edges.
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
        // Four corners.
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
        .corner_radius(Radius::Xl)
        .border(1.0, theme.border_active)
        .filter(theme.chrome_shadow());

    if let Some(mat) = theme.dock_material() {
        dock_style = dock_style.with_material(mat);
    } else {
        dock_style = dock_style.background(theme.chrome_solid);
    }

    let items: [(&'static str, &'static str, Option<WindowId>, ShellAction); 4] = [
        (
            "dock-live-gpu",
            "Live GPU",
            Some(WindowId::LiveGpu),
            ShellAction::DockActivate(WindowId::LiveGpu),
        ),
        (
            "dock-activity",
            "Activity",
            Some(WindowId::Activity),
            ShellAction::DockActivate(WindowId::Activity),
        ),
        (
            "dock-inspector",
            "Inspector",
            Some(WindowId::Inspector),
            ShellAction::DockActivate(WindowId::Inspector),
        ),
        (
            "dock-switcher",
            "Window Switcher (Tab)",
            None,
            ShellAction::ToggleSwitcher,
        ),
    ];

    let mut dock = View::new().key("desktop-dock").style(dock_style);

    for (idx, (key, label, win_id, action)) in items.into_iter().enumerate() {
        let lift = state.dock_hover[idx].position();
        let q_click = Rc::clone(actions);
        let q_enter = Rc::clone(actions);
        let q_leave = Rc::clone(actions);

        let is_open = win_id.is_some_and(|id| state.window(id).is_open());
        let is_focused = win_id.is_some_and(|id| state.focused_window() == Some(id));

        let icon = build_dock_icon(idx);
        let dot_color = if is_focused {
            theme.accent
        } else if is_open {
            theme.text_muted
        } else {
            Color::TRANSPARENT
        };

        let tile = View::new()
            .key(key)
            .role(Role::Button)
            .label(label)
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
                    .translation(0.0, -lift * 6.0)
                    .subtree_scale(1.0 + lift * 0.08)
                    .cursor(CursorStyle::Pointer),
            )
            .pressed_style(StyleOverride::new().scale(0.94))
            .child(icon)
            .child(
                View::new().style(
                    Style::new()
                        .width(5.0)
                        .height(5.0)
                        .shape(Shape::Ellipse)
                        .background(dot_color),
                ),
            );
        dock = dock.child(tile);
    }

    dock
}

/// Procedural SDF dock icons (zero external bitmap assets).
fn build_dock_icon(index: usize) -> View {
    match index {
        // 0: Live GPU — deep teal-blue badge with concentric orbital ring.
        0 => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Md)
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
        // 1: Activity — emerald-slate badge with crisp signal bars.
        1 => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Md)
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
        // 2: Inspector — violet-indigo glass prism tile.
        2 => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Md)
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
        // 3: Window Switcher — warm amber-orange overlapping card glyph.
        _ => View::new()
            .style(
                Style::new()
                    .width(40.0)
                    .height(40.0)
                    .corner_radius(Radius::Md)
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

fn build_dock_tooltip(state: &DesktopState, theme: &DesktopTheme) -> Option<View> {
    let idx = state.hovered_dock?;
    let label = match idx {
        0 => "Live GPU",
        1 => "Activity",
        2 => "Inspector",
        _ => "Switcher (Tab)",
    };

    const DOCK_W: f32 = 264.0;
    const TIP_W: f32 = 120.0;
    let dock_x = (state.viewport.0 - DOCK_W) * 0.5;
    let item_cx = dock_x + 28.0 + idx as f32 * 60.0 + 14.0;
    let tip_x = (item_cx - TIP_W * 0.5).clamp(12.0, state.viewport.0 - TIP_W - 12.0);
    let tip_y = state.viewport.1 - 110.0;

    let mut style = Style::new()
        .position(Position::Absolute)
        .left(tip_x)
        .top(tip_y)
        .width(TIP_W)
        .height(26.0)
        .z_index(94.0)
        .corner_radius(Radius::Full)
        .border(1.0, theme.border_inactive)
        .center();

    if let Some(mat) = theme.tooltip_material() {
        style = style.with_material(mat);
    } else {
        style = style.background(theme.chrome_solid);
    }

    Some(
        View::new().key("dock-tooltip").style(style).child(
            View::new()
                .text(label)
                .text_tier(TextTier::Caption)
                .text_weight(FontWeight::Medium)
                .text_color(theme.text_primary),
        ),
    )
}

fn build_snap_preview(state: &DesktopState, theme: &DesktopTheme) -> Option<View> {
    let zone = state.snap_preview?;
    let opacity = state.snap_preview_spring.position().max(0.15);
    let r = snap_rect(zone, state.viewport);

    Some(
        View::new()
            .key("snap-preview")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(r.x)
                    .top(r.y)
                    .width(r.width)
                    .height(r.height)
                    .z_index(95.0)
                    .corner_radius(Radius::Lg)
                    .background(theme.snap_fill())
                    .border(2.0, theme.accent.with_alpha(0.78))
                    .opacity(opacity)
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
    )
}

fn build_switcher_hud(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
    const HUD_W: f32 = 520.0;
    const HUD_H: f32 = 164.0;
    let x = (state.viewport.0 - HUD_W) * 0.5;
    let y = (state.viewport.1 - HUD_H) * 0.5 - 16.0;
    let t = state.switcher_spring.position().clamp(0.0, 1.0);

    let mut style = Style::new()
        .position(Position::Absolute)
        .left(x)
        .top(y)
        .width(HUD_W)
        .height(HUD_H)
        .z_index(110.0)
        .column()
        .padding(Space::Md)
        .gap(Space::Md)
        .corner_radius(Radius::Xl)
        .border(1.0, theme.border_active)
        .opacity(t)
        .subtree_scale(0.94 + t * 0.06)
        .filter(theme.chrome_shadow());

    if let Some(mat) = theme.menu_material() {
        style = style.with_material(mat);
    } else {
        style = style.background(theme.chrome_solid);
    }

    let mut cards = View::new().style(
        Style::new()
            .width_percent(100.0)
            .flex_grow(1.0)
            .row()
            .gap(Space::Sm),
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
                .on_click(move || emit(&q, ShellAction::PickSwitcher(id)))
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .column()
                        .align(AlignItems::Center)
                        .justify(JustifyContent::Center)
                        .gap(Space::Xs)
                        .padding(Space::Sm)
                        .corner_radius(Radius::Lg)
                        .background(if selected {
                            theme.accent_soft
                        } else {
                            theme.chip_bg
                        })
                        .border(
                            if selected { 2.0 } else { 1.0 },
                            if selected {
                                theme.accent
                            } else {
                                theme.divider
                            },
                        )
                        .cursor(CursorStyle::Pointer),
                )
                .child(build_dock_icon(id.index()))
                .child(
                    View::new()
                        .text(id.title())
                        .text_tier(TextTier::Control)
                        .text_weight(FontWeight::SemiBold)
                        .text_color(theme.text_primary),
                )
                .child(
                    View::new()
                        .text(status)
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_muted),
                ),
        );
    }

    View::new()
        .key("switcher-hud")
        .style(style)
        .child(cards)
        .child(
            View::new()
                .text("Tab: next window · Enter or Click: focus · Esc: dismiss")
                .text_tier(TextTier::Caption)
                .text_color(theme.text_muted),
        )
}

fn build_compositor_hud(state: &DesktopState, theme: &DesktopTheme, actions: &ActionQueue) -> View {
    const HUD_W: f32 = 252.0;
    let x = (state.viewport.0 - HUD_W - 14.0).max(12.0);
    let y = MENU_BAR_HEIGHT + 14.0;

    let mut style = Style::new()
        .position(Position::Absolute)
        .left(x)
        .top(y)
        .width(HUD_W)
        .z_index(120.0)
        .column()
        .padding(Space::Md)
        .gap(Space::Xs)
        .corner_radius(Radius::Lg)
        .border(1.0, theme.border_active)
        .filter(theme.chrome_shadow());

    if let Some(mat) = theme.menu_material() {
        style = style.with_material(mat);
    } else {
        style = style.background(theme.chrome_solid);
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
                    .text_color(theme.text_muted),
            )
            .child(
                View::new()
                    .text(v)
                    .text_tier(TextTier::Caption)
                    .text_weight(FontWeight::SemiBold)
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
                .text("COMPOSITOR TELEMETRY")
                .text_tier(TextTier::Caption)
                .text_weight(FontWeight::SemiBold)
                .text_color(theme.accent),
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
                "NodeTransform (0 layout)".to_string()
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
                .on_click(move || emit(&q, ShellAction::CycleDebugOverlay))
                .style(
                    Style::new()
                        .width_percent(100.0)
                        .height(24.0)
                        .margin_top(4.0)
                        .corner_radius(Radius::Md)
                        .background(theme.chip_bg)
                        .center()
                        .cursor(CursorStyle::Pointer),
                )
                .hover_style(StyleOverride::new().background(theme.chip_hover))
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

    hud
}
